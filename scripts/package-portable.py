#!/usr/bin/env python3
"""Stage and archive fail-closed Windows/Linux NeoFlash preview packages.

The platform wrappers build NeoFlash and its web runtime, stage the exact Rust
license closure, then call this tool in two phases.  ``stage`` validates and
copies immutable inputs.  This leaves a narrow window for optional platform
signing.  ``finalize`` hashes the final bytes and creates a deterministic ZIP
or tar.gz plus a checksum file covering both the application archive and the
bundled-media corresponding-source archive.
"""

from __future__ import annotations

import argparse
import fnmatch
import gzip
import hashlib
import json
import os
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import uuid
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path, PurePosixPath
from typing import Any, Iterable, Mapping
from urllib.parse import urlparse


DETERMINISTIC_MTIME = 315_532_800  # 1980-01-01 UTC, valid for ZIP.
SHA_LINE = re.compile(r"^([0-9a-fA-F]{64})  (.+)$")
PINS_PATH = Path(__file__).with_name("portable-media-pins.json")
PINS = json.loads(PINS_PATH.read_text(encoding="utf-8"))
MAX_MANIFEST_BYTES = 64 * 1024 * 1024
CACHE_REFERENCE = re.compile(
    r"\.cache/downloads/([A-Za-z0-9_.+-]+_[0-9a-f]{64}\.tar\.xz)"
)
BUILD_IDENTITY_PREFIX = b"__NEOFLASH_BUILD_IDENTITY__:v1:"
BUILD_IDENTITY_RE = re.compile(
    rb"__NEOFLASH_BUILD_IDENTITY__:v1:version=([^\r\n:]+):commit=([^\r\n:]+):build=([0-9]+)"
)
SEMVER_CORE_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$")
_replace_file = os.replace


class PortablePackageError(RuntimeError):
    """The requested portable package cannot be proven complete."""


def fs_path(path: Path) -> Path:
    resolved = path.resolve()
    if os.name != "nt":
        return resolved
    raw = str(resolved)
    if raw.startswith("\\\\?\\"):
        return resolved
    if raw.startswith("\\\\"):
        return Path("\\\\?\\UNC\\" + raw[2:])
    return Path("\\\\?\\" + raw)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with fs_path(path).open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def canonical_json(value: Any) -> str:
    return json.dumps(value, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


def safe_relative_path(raw: str) -> PurePosixPath:
    normalized = raw.replace("\\", "/")
    path = PurePosixPath(normalized)
    if (
        not normalized
        or path.is_absolute()
        or any(part in ("", ".", "..") for part in path.parts)
        or (path.parts and ":" in path.parts[0])
    ):
        raise PortablePackageError(f"unsafe relative path: {raw!r}")
    return path


def safe_archive_root(raw: str) -> str:
    path = safe_relative_path(raw)
    if len(path.parts) != 1 or "/" in raw or "\\" in raw:
        raise PortablePackageError(f"archive root must be one safe path component: {raw!r}")
    return path.name


def require_output_child(path: Path, root: Path, label: str) -> None:
    resolved = path.resolve()
    allowed = root.resolve()
    if resolved == allowed or not resolved.is_relative_to(allowed) or ".git" in resolved.parts:
        raise PortablePackageError(
            f"refusing unsafe {label}; expected a child of {allowed}: {resolved}"
        )


def require_output_child_any(path: Path, roots: Iterable[Path], label: str) -> None:
    resolved = path.resolve()
    allowed_roots = [root.resolve() for root in roots]
    if ".git" in resolved.parts or not any(
        resolved != allowed and resolved.is_relative_to(allowed)
        for allowed in allowed_roots
    ):
        joined = ", ".join(str(r) for r in allowed_roots)
        raise PortablePackageError(
            f"refusing unsafe {label}; expected a child of [{joined}]: {resolved}"
        )


def format_build_identity_marker(version: str, commit: str, build_number: int) -> bytes:
    if type(build_number) is not int or build_number < 1:
        raise PortablePackageError(f"invalid build_number for identity marker: {build_number!r}")
    ver_clean = version.strip()
    commit_clean = commit.strip()
    if not ver_clean or not commit_clean:
        raise PortablePackageError("version and commit must be non-empty for identity marker")
    return (
        f"__NEOFLASH_BUILD_IDENTITY__:v1:version={ver_clean}:"
        f"commit={commit_clean}:build={build_number}\n"
    ).encode("utf-8")


def verify_executable_build_identity(
    executable: Path,
    *,
    platform: str,
    version: str,
    commit: str,
    build_number: int,
    verify_cli: bool = False,
    label: str = "NeoFlash executable",
) -> None:
    require_file(executable, label)
    commit_clean = commit.strip()
    ver_clean = version.strip()
    if not ver_clean or not commit_clean or commit_clean in ("dev", "unknown"):
        raise PortablePackageError(
            f"refusing to package {label} with unpinned commit/version ({ver_clean!r}, {commit_clean!r})"
        )
    if type(build_number) is not int or build_number < 1:
        raise PortablePackageError(
            f"refusing to package {label} with non-positive build_number: {build_number!r}"
        )

    data = executable.read_bytes()
    marker_verified = False
    if BUILD_IDENTITY_PREFIX in data:
        matches = BUILD_IDENTITY_RE.findall(data)
        if not matches:
            raise PortablePackageError(f"{label} carries a malformed build identity marker: {executable}")
        expected_tuple = (ver_clean.encode("utf-8"), commit_clean.encode("utf-8"), str(build_number).encode("ascii"))
        for found in matches:
            if found != expected_tuple:
                got_ver = found[0].decode("utf-8", errors="replace")
                got_commit = found[1].decode("utf-8", errors="replace")
                got_build = int(found[2].decode("ascii"))
                raise PortablePackageError(
                    f"{label} embedded build identity (version={got_ver!r}, commit={got_commit!r}, "
                    f"build_number={got_build}) does not match manifest "
                    f"(version={ver_clean!r}, commit={commit_clean!r}, build_number={build_number})"
                )
        marker_verified = True
    else:
        if commit_clean.encode("utf-8") not in data or ver_clean.encode("utf-8") not in data:
            raise PortablePackageError(
                f"{label} does not embed expected version={ver_clean!r} and commit={commit_clean!r}: {executable}"
            )

    native_can_run = (
        (platform == "linux-x64" and sys.platform.startswith("linux"))
        or (platform == "windows-x64" and os.name == "nt")
    )
    if verify_cli or not marker_verified:
        if not verify_cli and not native_can_run:
            raise PortablePackageError(
                f"{label} lacks embedded build identity marker required for cross-OS verification: {executable}"
            )
        with tempfile.TemporaryDirectory(prefix="neoflash-id-probe-") as tmp_raw:
            probe_dir = Path(tmp_raw) / "isolated"
            probe_dir.mkdir(parents=True, exist_ok=True)
            exe_name = "neoflash-editor.exe" if platform == "windows-x64" else "neoflash-editor"
            probe_exe = probe_dir / exe_name
            shutil.copy2(executable, probe_exe)
            if os.name != "nt":
                probe_exe.chmod(0o755)
            try:
                proc = subprocess.run(
                    [str(probe_exe), "--headless", "version"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    timeout=30,
                    check=False,
                )
            except OSError as error:
                raise PortablePackageError(
                    f"could not execute {label} --headless version for identity check: {error}"
                ) from error
            if proc.returncode != 0:
                raise PortablePackageError(
                    f"{label} --headless version failed (exit {proc.returncode}): {proc.stderr.strip()}"
                )
            try:
                payload = json.loads(proc.stdout)
            except json.JSONDecodeError as error:
                raise PortablePackageError(
                    f"{label} --headless version emitted invalid JSON: {proc.stdout!r}"
                ) from error
            if (
                not isinstance(payload, dict)
                or payload.get("ok") is not True
                or payload.get("version") != ver_clean
                or payload.get("commit") != commit_clean
                or payload.get("build_number") != build_number
            ):
                raise PortablePackageError(
                    f"{label} headless identity {payload!r} does not match manifest "
                    f"(version={ver_clean!r}, commit={commit_clean!r}, build_number={build_number})"
                )


def derive_msix_identity_version(version: str, build_number: int) -> str:
    """Derive monotonic 4-part Windows Appx/MSIX Identity.Version ({major}.{minor}.{patch}.{build_u16})."""
    if type(build_number) is not int or build_number < 1 or build_number > 65535:
        raise PortablePackageError(
            f"MSIX Identity.Version requires an integer build_number in 1..=65535, got {build_number!r}"
        )
    match = SEMVER_CORE_RE.fullmatch(version.strip())
    if not match:
        raise PortablePackageError(
            f"cannot derive 4-part MSIX Identity.Version from non-semver version {version!r}"
        )
    major, minor, patch = (int(part) for part in match.groups())
    for label, comp in (("major", major), ("minor", minor), ("patch", patch)):
        if comp < 0 or comp > 65535:
            raise PortablePackageError(
                f"MSIX Identity.Version {label} component out of UInt16 range (0..=65535): {comp}"
            )
    return f"{major}.{minor}.{patch}.{build_number}"


def apply_msix_manifest_identity(
    manifest_path: Path,
    *,
    version: str,
    build_number: int,
    publisher: str | None = None,
) -> str:
    require_file(manifest_path, "Windows AppxManifest.xml")
    msix_version = derive_msix_identity_version(version, build_number)
    ET.register_namespace("", "http://schemas.microsoft.com/appx/manifest/foundation/windows10")
    ET.register_namespace("uap", "http://schemas.microsoft.com/appx/manifest/uap/windows10")
    ET.register_namespace(
        "rescap",
        "http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities",
    )
    try:
        tree = ET.parse(manifest_path)
    except ET.ParseError as error:
        raise PortablePackageError(f"invalid AppxManifest.xml {manifest_path}: {error}") from error
    root = tree.getroot()
    ns = {"appx": "http://schemas.microsoft.com/appx/manifest/foundation/windows10"}
    identity = root.find("appx:Identity", ns)
    if identity is None:
        identity = root.find("Identity")
    if identity is None:
        raise PortablePackageError(f"AppxManifest.xml lacks <Identity> element: {manifest_path}")
    identity.set("Version", msix_version)
    if publisher is not None:
        if not publisher.strip():
            raise PortablePackageError("MSIX Publisher subject must not be empty")
        identity.set("Publisher", publisher.strip())
    xml_bytes = ET.tostring(root, encoding="utf-8", xml_declaration=True)
    manifest_path.write_bytes(xml_bytes + b"\n")
    return msix_version


def parse_sha_manifest(text: str, label: str) -> dict[str, str]:
    result: dict[str, str] = {}
    for line_number, raw_line in enumerate(text.splitlines(), 1):
        if not raw_line.strip():
            continue
        match = SHA_LINE.fullmatch(raw_line)
        if not match:
            raise PortablePackageError(
                f"{label}:{line_number}: expected '<sha256>  <relative-path>'"
            )
        digest, raw_path = match.groups()
        path = safe_relative_path(raw_path).as_posix()
        if path in result:
            raise PortablePackageError(f"{label}: duplicate checksum path {path!r}")
        result[path] = digest.lower()
    if not result:
        raise PortablePackageError(f"{label}: checksum manifest is empty")
    return result


def require_file(path: Path, label: str) -> None:
    if not path.is_file() or path.stat().st_size == 0:
        raise PortablePackageError(f"missing or empty {label}: {path}")


FORBIDDEN_WINDOWS_CRT_DLL_PATTERNS = (
    "vcruntime*",
    "msvcp*",
    "ucrtbase_d*",
    "api-ms-win-crt-*",
    "concrt*",
)


def check_binary_magic(path: Path, platform: str, label: str) -> None:
    require_file(path, label)
    with path.open("rb") as handle:
        magic = handle.read(4)
    if platform == "windows-x64" and magic[:2] != b"MZ":
        raise PortablePackageError(f"{label} is not a Windows PE executable: {path}")
    if platform == "linux-x64" and magic != b"\x7fELF":
        raise PortablePackageError(f"{label} is not a Linux ELF executable: {path}")


def _pe_rva_to_offset(
    rva: int,
    sections: list[tuple[int, int, int, int]],
    size_of_headers: int,
    file_len: int,
) -> int | None:
    if rva < 0:
        return None
    for va, vsize, raw_ptr, raw_size in sections:
        mapped_span = max(vsize, raw_size) if vsize > 0 else raw_size
        if va <= rva < va + mapped_span:
            delta = rva - va
            if delta >= raw_size:
                return None
            offset = raw_ptr + delta
            return offset if 0 <= offset < file_len else None
    if 0 <= rva < min(size_of_headers, file_len):
        return rva
    return None


def _read_pe_cstring(data: bytes, offset: int, label: str) -> str:
    end = data.find(b"\x00", offset, min(len(data), offset + 260))
    if end == -1:
        raise PortablePackageError(f"{label} contains an unterminated PE import DLL name")
    raw = data[offset:end]
    if not raw:
        raise PortablePackageError(f"{label} contains an empty PE import DLL name")
    try:
        return raw.decode("ascii")
    except UnicodeDecodeError as error:
        raise PortablePackageError(f"{label} contains a non-ASCII PE import DLL name") from error


def parse_pe64_imported_dlls(path: Path, label: str = "Windows PE executable") -> list[str]:
    """Parse ``IMAGE_DOS_HEADER`` -> ``IMAGE_NT_HEADERS64`` -> import table DLL names."""
    require_file(path, label)
    data = path.read_bytes()
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise PortablePackageError(f"{label} lacks a valid IMAGE_DOS_HEADER: {path}")
    (e_lfanew,) = struct.unpack_from("<I", data, 0x3C)
    if e_lfanew < 0x40 or e_lfanew + 24 > len(data):
        raise PortablePackageError(f"{label} has an out-of-bounds PE e_lfanew offset: {path}")
    if data[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
        raise PortablePackageError(f"{label} lacks an IMAGE_NT_HEADERS64 PE signature: {path}")

    (
        machine,
        num_sections,
        _timestamp,
        _sym_ptr,
        _num_syms,
        size_of_optional_header,
        _characteristics,
    ) = struct.unpack_from("<HHIIIHH", data, e_lfanew + 4)
    if machine != 0x8664:
        raise PortablePackageError(
            f"{label} is not an x86_64 PE32+ image (machine=0x{machine:04x}): {path}"
        )
    opt_offset = e_lfanew + 24
    if size_of_optional_header < 112 or opt_offset + size_of_optional_header > len(data):
        raise PortablePackageError(f"{label} has a truncated IMAGE_OPTIONAL_HEADER64: {path}")
    (opt_magic,) = struct.unpack_from("<H", data, opt_offset)
    if opt_magic != 0x020B:
        raise PortablePackageError(
            f"{label} is not a PE32+ executable (optional magic=0x{opt_magic:04x}): {path}"
        )

    (size_of_headers,) = struct.unpack_from("<I", data, opt_offset + 60)
    (num_rva_and_sizes,) = struct.unpack_from("<I", data, opt_offset + 108)
    max_dirs = min(num_rva_and_sizes, (size_of_optional_header - 112) // 8)

    sec_table_offset = opt_offset + size_of_optional_header
    if num_sections == 0 or sec_table_offset + num_sections * 40 > len(data):
        raise PortablePackageError(f"{label} has an invalid PE section table: {path}")
    sections: list[tuple[int, int, int, int]] = []
    for index in range(num_sections):
        entry_off = sec_table_offset + index * 40
        vsize, va, raw_size, raw_ptr = struct.unpack_from("<IIII", data, entry_off + 8)
        if raw_size > 0 and raw_ptr + raw_size > len(data):
            raise PortablePackageError(
                f"{label} section {index} exceeds file size ({raw_ptr + raw_size} > {len(data)}): {path}"
            )
        sections.append((va, vsize, raw_ptr, raw_size))

    imported_dlls: list[str] = []

    # IMAGE_DIRECTORY_ENTRY_IMPORT (index 1)
    if max_dirs > 1:
        import_rva, import_size = struct.unpack_from("<II", data, opt_offset + 112 + 8)
        if import_rva != 0 and import_size != 0:
            cursor_rva = import_rva
            for _ in range(4096):
                desc_off = _pe_rva_to_offset(cursor_rva, sections, size_of_headers, len(data))
                if desc_off is None or desc_off + 20 > len(data):
                    raise PortablePackageError(
                        f"{label} has an unmappable IMAGE_IMPORT_DESCRIPTOR at RVA 0x{cursor_rva:x}: {path}"
                    )
                orig_thunk, ts, fwd, name_rva, first_thunk = struct.unpack_from(
                    "<IIIII", data, desc_off
                )
                if (orig_thunk, ts, fwd, name_rva, first_thunk) == (0, 0, 0, 0, 0):
                    break
                name_off = _pe_rva_to_offset(name_rva, sections, size_of_headers, len(data))
                if name_off is None:
                    raise PortablePackageError(
                        f"{label} has an unmappable import DLL name RVA 0x{name_rva:x}: {path}"
                    )
                imported_dlls.append(_read_pe_cstring(data, name_off, label))
                cursor_rva += 20
            else:
                raise PortablePackageError(
                    f"{label} import descriptor table exceeds 4096 entries: {path}"
                )

    # IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT (index 13, ImgDelayDescr = 32 bytes, rvaDLLName at +4)
    if max_dirs > 13:
        delay_rva, delay_size = struct.unpack_from("<II", data, opt_offset + 112 + 13 * 8)
        if delay_rva != 0 and delay_size != 0:
            cursor_rva = delay_rva
            for _ in range(4096):
                desc_off = _pe_rva_to_offset(cursor_rva, sections, size_of_headers, len(data))
                if desc_off is None or desc_off + 32 > len(data):
                    raise PortablePackageError(
                        f"{label} has an unmappable delay-import descriptor at RVA 0x{cursor_rva:x}: {path}"
                    )
                fields = struct.unpack_from("<8I", data, desc_off)
                if all(v == 0 for v in fields):
                    break
                name_rva = fields[1]
                name_off = _pe_rva_to_offset(name_rva, sections, size_of_headers, len(data))
                if name_off is None:
                    raise PortablePackageError(
                        f"{label} has an unmappable delay-import DLL name RVA 0x{name_rva:x}: {path}"
                    )
                imported_dlls.append(_read_pe_cstring(data, name_off, label))
                cursor_rva += 32

    return imported_dlls


def audit_windows_pe_imports(path: Path, label: str = "NeoFlash executable") -> list[str]:
    """Fail closed if a Windows x64 PE32+ executable links dynamic MSVC/UCRT redistributables."""
    dlls = parse_pe64_imported_dlls(path, label)
    forbidden = [
        dll
        for dll in dlls
        if any(
            fnmatch.fnmatchcase(dll.lower(), pattern)
            for pattern in FORBIDDEN_WINDOWS_CRT_DLL_PATTERNS
        )
    ]
    if forbidden:
        joined = ", ".join(forbidden)
        raise PortablePackageError(
            f"{label} dynamically imports forbidden MSVC/UCRT runtime DLL(s) [{joined}]; "
            "build Windows releases with RUSTFLAGS='-C target-feature=+crt-static' so clean "
            f"Windows installations do not fail with STATUS_DLL_NOT_FOUND: {path}"
        )
    return dlls


DEFAULT_WINDOWS_TIMESTAMP_URL = "http://timestamp.digicert.com"
FORBIDDEN_PROVENANCE_SECRET_KEYS = frozenset(
    {
        "password",
        "pfx_password",
        "pfx_path",
        "private_key",
        "secret",
        "token",
        "NEOFLASH_WINDOWS_PFX_PASSWORD",
        "NEOFLASH_WINDOWS_PFX_PATH",
    }
)


def has_pe64_authenticode_table(path: Path, label: str = "Windows PE binary") -> bool:
    """Return True when a PE32+ image carries a non-empty Authenticode Security Directory."""
    require_file(path, label)
    data = path.read_bytes()
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise PortablePackageError(f"{label} lacks an IMAGE_DOS_HEADER: {path}")
    (e_lfanew,) = struct.unpack_from("<I", data, 0x3C)
    if e_lfanew < 0x40 or e_lfanew + 24 > len(data) or data[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
        raise PortablePackageError(f"{label} lacks a valid PE signature: {path}")
    (_machine, _num_sections, _ts, _sym_ptr, _num_syms, opt_size, _chars) = struct.unpack_from(
        "<HHIIIHH", data, e_lfanew + 4
    )
    opt_offset = e_lfanew + 24
    if opt_size < 112 + 5 * 8 or opt_offset + opt_size > len(data):
        return False
    (num_dirs,) = struct.unpack_from("<I", data, opt_offset + 108)
    if num_dirs <= 4:
        return False
    sec_file_offset, sec_size = struct.unpack_from("<II", data, opt_offset + 112 + 4 * 8)
    if sec_file_offset == 0 or sec_size < 8:
        return False
    if sec_file_offset + sec_size > len(data):
        raise PortablePackageError(
            f"{label} has a truncated Authenticode WIN_CERTIFICATE directory: {path}"
        )
    return True


def resolve_windows_authenticode_config(
    env: Mapping[str, str],
    *,
    sign_requested: bool = False,
) -> dict[str, Any]:
    """Validate Windows Authenticode signing configuration fail-closed without leaking secrets."""
    env_sign_raw = env.get("NEOFLASH_WINDOWS_SIGN", "").strip().lower()
    if env_sign_raw not in ("", "0", "1", "false", "true", "no", "yes"):
        raise PortablePackageError(
            f"invalid NEOFLASH_WINDOWS_SIGN value {env_sign_raw!r}; expected 0/1 or true/false"
        )
    require_signing = sign_requested or env_sign_raw in ("1", "true", "yes")

    cert_sha1 = (
        env.get("NEOFLASH_WINDOWS_CERT_SHA1", "").strip()
        or env.get("NEOFLASH_WINDOWS_CERT_THUMBPRINT", "").strip()
    )
    pfx_raw = env.get("NEOFLASH_WINDOWS_PFX_PATH", "").strip()
    has_pfx_password = bool(env.get("NEOFLASH_WINDOWS_PFX_PASSWORD", ""))
    timestamp_url = (
        env.get("NEOFLASH_WINDOWS_TIMESTAMP_URL", "").strip() or DEFAULT_WINDOWS_TIMESTAMP_URL
    )

    parsed_ts = urlparse(timestamp_url)
    if (
        parsed_ts.scheme not in ("http", "https")
        or not parsed_ts.hostname
        or parsed_ts.username is not None
        or parsed_ts.password is not None
        or any(ch.isspace() for ch in timestamp_url)
    ):
        raise PortablePackageError(
            f"invalid Authenticode timestamp URL: {timestamp_url!r}"
        )

    if cert_sha1 and pfx_raw:
        raise PortablePackageError(
            "ambiguous Windows signing configuration: specify either NEOFLASH_WINDOWS_CERT_SHA1 "
            "or NEOFLASH_WINDOWS_PFX_PATH, not both"
        )
    if has_pfx_password and not pfx_raw:
        raise PortablePackageError(
            "NEOFLASH_WINDOWS_PFX_PASSWORD is set without NEOFLASH_WINDOWS_PFX_PATH"
        )

    if not cert_sha1 and not pfx_raw:
        if require_signing:
            raise PortablePackageError(
                "Windows Authenticode signing was requested (-Sign), but neither "
                "NEOFLASH_WINDOWS_CERT_SHA1 nor NEOFLASH_WINDOWS_PFX_PATH is configured"
            )
        return {
            "enabled": False,
            "mode": "unsigned",
            "cert_sha1": None,
            "pfx_path": None,
            "has_pfx_password": False,
            "timestamp_url": timestamp_url,
            "file_digest_algorithm": "SHA256",
            "timestamp_digest_algorithm": "SHA256",
        }

    if cert_sha1:
        if not re.fullmatch(r"[0-9a-fA-F]{40}", cert_sha1):
            raise PortablePackageError(
                "NEOFLASH_WINDOWS_CERT_SHA1 must be an exact 40-hex SHA-1 certificate thumbprint"
            )
        return {
            "enabled": True,
            "mode": "cert_store_sha1",
            "cert_sha1": cert_sha1.upper(),
            "pfx_path": None,
            "has_pfx_password": False,
            "timestamp_url": timestamp_url,
            "file_digest_algorithm": "SHA256",
            "timestamp_digest_algorithm": "SHA256",
        }

    pfx_path = Path(pfx_raw)
    require_file(pfx_path, "Windows Authenticode PFX certificate")
    return {
        "enabled": True,
        "mode": "pfx_file",
        "cert_sha1": None,
        "pfx_path": pfx_path,
        "has_pfx_password": has_pfx_password,
        "timestamp_url": timestamp_url,
        "file_digest_algorithm": "SHA256",
        "timestamp_digest_algorithm": "SHA256",
    }


def _assert_no_provenance_secrets(node: Any) -> None:
    if isinstance(node, dict):
        for key, val in node.items():
            if str(key) in FORBIDDEN_PROVENANCE_SECRET_KEYS or "password" in str(key).lower():
                raise PortablePackageError(
                    f"refusing to write secret-bearing key {key!r} into BUNDLE-PROVENANCE.json"
                )
            _assert_no_provenance_secrets(val)
    elif isinstance(node, list):
        for item in node:
            _assert_no_provenance_secrets(item)


def render_windows_install_script(version: str, build_number: int) -> str:
    safe_ver = version.replace("'", "''")
    return f"""#!/usr/bin/env pwsh
# Per-user NeoFlash {safe_ver} (build {build_number}) Windows installer — zero UAC elevation required.
param(
    [string]$InstallDir = "",
    [switch]$NoShortcut,
    [switch]$NoFileAssociation
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$SourceDir = $PSScriptRoot
$SourceExe = Join-Path $SourceDir "neoflash-editor.exe"
if (-not (Test-Path -LiteralPath $SourceExe -PathType Leaf)) {{
    throw "Cannot install NeoFlash: neoflash-editor.exe was not found next to Install-NeoFlash.ps1 ($SourceDir)."
}}

if ([string]::IsNullOrWhiteSpace($InstallDir)) {{
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {{
        throw "LOCALAPPDATA is not set; pass -InstallDir explicitly."
    }}
    $TargetDir = Join-Path $env:LOCALAPPDATA "Programs\\NeoFlash"
}} else {{
    $TargetDir = [System.IO.Path]::GetFullPath($InstallDir)
}}

$RootCheck = [System.IO.Path]::GetPathRoot($TargetDir)
if ([string]::IsNullOrWhiteSpace($TargetDir) -or ($TargetDir.TrimEnd('\\') -ieq $RootCheck.TrimEnd('\\'))) {{
    throw "Refusing unsafe installation directory: $TargetDir"
}}

$NormalizedSource = [System.IO.Path]::GetFullPath($SourceDir).TrimEnd('\\', '/')
$NormalizedTarget = $TargetDir.TrimEnd('\\', '/')
if ($NormalizedSource -ine $NormalizedTarget) {{
    if (Test-Path -LiteralPath $TargetDir) {{
        $TargetItem = Get-Item -LiteralPath $TargetDir -Force
        if (($TargetItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {{
            throw "Refusing to install into a symlink or reparse point: $TargetDir"
        }}
        if (-not $TargetItem.PSIsContainer) {{
            throw "Refusing to overwrite existing file at installation path: $TargetDir"
        }}
        $ExistingEntries = @(Get-ChildItem -LiteralPath $TargetDir -Force)
        if ($ExistingEntries.Count -gt 0) {{
            $BuildMetaMarker = Join-Path $TargetDir 'BUILD_METADATA.json'
            $SumsMarker = Join-Path $TargetDir 'PACKAGE-SHA256SUMS.txt'
            if (-not ((Test-Path -LiteralPath $BuildMetaMarker -PathType Leaf) -and (Test-Path -LiteralPath $SumsMarker -PathType Leaf))) {{
                throw "Refusing to overwrite non-empty directory without NeoFlash package markers (BUILD_METADATA.json and PACKAGE-SHA256SUMS.txt): $TargetDir"
            }}
        }}
    }}
    $ParentDir = Split-Path -Parent $TargetDir
    New-Item -ItemType Directory -Force -Path $ParentDir | Out-Null
    $StagingDir = "$TargetDir.staging-$PID"
    $RollbackDir = "$TargetDir.rollback-$PID"
    Remove-Item -LiteralPath $StagingDir -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $RollbackDir -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $StagingDir | Out-Null
    Copy-Item -Path (Join-Path $SourceDir "*") -Destination $StagingDir -Recurse -Force
    $HadExisting = Test-Path -LiteralPath $TargetDir
    if ($HadExisting) {{
        Move-Item -LiteralPath $TargetDir -Destination $RollbackDir -Force
    }}
    try {{
        Move-Item -LiteralPath $StagingDir -Destination $TargetDir -Force
    }} catch {{
        Remove-Item -LiteralPath $TargetDir -Recurse -Force -ErrorAction SilentlyContinue
        if ($HadExisting -and (Test-Path -LiteralPath $RollbackDir)) {{
            Move-Item -LiteralPath $RollbackDir -Destination $TargetDir -Force
        }}
        throw
    }}
    Remove-Item -LiteralPath $RollbackDir -Recurse -Force -ErrorAction SilentlyContinue
}}

$InstalledExe = Join-Path $TargetDir "neoflash-editor.exe"
$IconCandidate = Join-Path $TargetDir "NeoFlash.ico"
$DisplayIcon = if (Test-Path -LiteralPath $IconCandidate -PathType Leaf) {{ $IconCandidate }} else {{ "$InstalledExe,0" }}

if (-not $NoShortcut -and -not [string]::IsNullOrWhiteSpace($env:APPDATA)) {{
    $StartMenuPrograms = Join-Path $env:APPDATA "Microsoft\\Windows\\Start Menu\\Programs"
    New-Item -ItemType Directory -Force -Path $StartMenuPrograms | Out-Null
    $ShortcutPath = Join-Path $StartMenuPrograms "NeoFlash.lnk"
    $Shell = New-Object -ComObject WScript.Shell
    $Shortcut = $Shell.CreateShortcut($ShortcutPath)
    $Shortcut.TargetPath = $InstalledExe
    $Shortcut.WorkingDirectory = $TargetDir
    $Shortcut.IconLocation = $DisplayIcon
    $Shortcut.Description = "NeoFlash Authoring Environment"
    $Shortcut.Save()
}}

if (-not $NoFileAssociation) {{
    $ExtKey = "HKCU:\\Software\\Classes\\.nflash"
    $ProgIdKey = "HKCU:\\Software\\Classes\\NeoFlash.Document"
    New-Item -Path $ExtKey -Force | Out-Null
    Set-ItemProperty -Path $ExtKey -Name "(Default)" -Value "NeoFlash.Document"
    Set-ItemProperty -Path $ExtKey -Name "Content Type" -Value "application/vnd.neoflash.project+json"

    New-Item -Path "$ProgIdKey\\DefaultIcon" -Force | Out-Null
    Set-ItemProperty -Path $ProgIdKey -Name "(Default)" -Value "NeoFlash Document"
    Set-ItemProperty -Path "$ProgIdKey\\DefaultIcon" -Name "(Default)" -Value "`"$DisplayIcon`""

    New-Item -Path "$ProgIdKey\\shell\\open\\command" -Force | Out-Null
    Set-ItemProperty -Path "$ProgIdKey\\shell\\open\\command" -Name "(Default)" -Value "`"$InstalledExe`" `"%1`""
}}

$UninstallScript = Join-Path $TargetDir "Uninstall-NeoFlash.ps1"
$UninstallKey = "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\NeoFlash"
$TotalBytes = (Get-ChildItem -LiteralPath $TargetDir -Recurse -File | Measure-Object -Property Length -Sum).Sum
$EstimatedKiB = [int][Math]::Ceiling([double]$TotalBytes / 1024.0)

New-Item -Path $UninstallKey -Force | Out-Null
Set-ItemProperty -Path $UninstallKey -Name "DisplayName" -Value "NeoFlash"
Set-ItemProperty -Path $UninstallKey -Name "DisplayVersion" -Value '{safe_ver}'
Set-ItemProperty -Path $UninstallKey -Name "Publisher" -Value "NeoFlash Contributors"
Set-ItemProperty -Path $UninstallKey -Name "InstallLocation" -Value $TargetDir
Set-ItemProperty -Path $UninstallKey -Name "DisplayIcon" -Value $DisplayIcon
Set-ItemProperty -Path $UninstallKey -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$UninstallScript`""
Set-ItemProperty -Path $UninstallKey -Name "QuietUninstallString" -Value "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$UninstallScript`" -Quiet"
Set-ItemProperty -Path $UninstallKey -Name "NoModify" -Type DWord -Value 1
Set-ItemProperty -Path $UninstallKey -Name "NoRepair" -Type DWord -Value 1
Set-ItemProperty -Path $UninstallKey -Name "EstimatedSize" -Type DWord -Value $EstimatedKiB

Write-Output "NeoFlash {safe_ver} installed per-user at $TargetDir"
"""


def render_windows_uninstall_script(version: str) -> str:
    safe_ver = version.replace("'", "''")
    return f"""#!/usr/bin/env pwsh
# Per-user NeoFlash {safe_ver} Windows uninstaller — preserves user %APPDATA%\\NeoFlash data.
param(
    [string]$InstallDir = "",
    [switch]$Quiet
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$UninstallKey = "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\NeoFlash"
$ExplicitInstallDir = -not [string]::IsNullOrWhiteSpace($InstallDir)
if ($ExplicitInstallDir) {{
    $TargetDir = [System.IO.Path]::GetFullPath($InstallDir)
}} elseif (Test-Path -LiteralPath $UninstallKey) {{
    $RegLoc = (Get-ItemProperty -Path $UninstallKey -Name "InstallLocation" -ErrorAction SilentlyContinue).InstallLocation
    if (-not [string]::IsNullOrWhiteSpace($RegLoc)) {{
        $TargetDir = [System.IO.Path]::GetFullPath($RegLoc)
    }} else {{
        $TargetDir = Join-Path $env:LOCALAPPDATA "Programs\\NeoFlash"
    }}
}} else {{
    $TargetDir = Join-Path $env:LOCALAPPDATA "Programs\\NeoFlash"
}}

$TargetExists = $false
if (-not [string]::IsNullOrWhiteSpace($TargetDir)) {{
    $RootCheck = [System.IO.Path]::GetPathRoot($TargetDir)
    if (-not [string]::IsNullOrWhiteSpace($RootCheck) -and ($TargetDir.TrimEnd('\\', '/') -ieq $RootCheck.TrimEnd('\\', '/'))) {{
        throw "Refusing unsafe uninstall target directory: $TargetDir"
    }}
    if (Test-Path -LiteralPath $TargetDir) {{
        $TargetItem = Get-Item -LiteralPath $TargetDir -Force
        if (($TargetItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {{
            throw "Refusing to uninstall symlink or reparse point: $TargetDir"
        }}
        if (-not $TargetItem.PSIsContainer) {{
            throw "Refusing to uninstall non-directory path: $TargetDir"
        }}
        $BuildMetaMarker = Join-Path $TargetDir 'BUILD_METADATA.json'
        $SumsMarker = Join-Path $TargetDir 'PACKAGE-SHA256SUMS.txt'
        if (-not ((Test-Path -LiteralPath $BuildMetaMarker -PathType Leaf) -and (Test-Path -LiteralPath $SumsMarker -PathType Leaf))) {{
            throw "Refusing to delete directory without NeoFlash package markers (BUILD_METADATA.json and PACKAGE-SHA256SUMS.txt): $TargetDir"
        }}
        $TargetExists = $true
    }} elseif ($ExplicitInstallDir) {{
        throw "Refusing to uninstall: specified installation directory does not exist: $TargetDir"
    }}
}} elseif ($ExplicitInstallDir) {{
    throw "Refusing empty explicit -InstallDir."
}}

if (-not [string]::IsNullOrWhiteSpace($env:APPDATA)) {{
    $ShortcutPath = Join-Path $env:APPDATA "Microsoft\\Windows\\Start Menu\\Programs\\NeoFlash.lnk"
    Remove-Item -LiteralPath $ShortcutPath -Force -ErrorAction SilentlyContinue
}}

$ExtKey = "HKCU:\\Software\\Classes\\.nflash"
if (Test-Path -LiteralPath $ExtKey) {{
    $CurrentProgId = (Get-ItemProperty -Path $ExtKey -Name "(Default)" -ErrorAction SilentlyContinue)."(Default)"
    if ($CurrentProgId -eq "NeoFlash.Document") {{
        Remove-Item -LiteralPath $ExtKey -Recurse -Force -ErrorAction SilentlyContinue
    }}
}}
$ProgIdKey = "HKCU:\\Software\\Classes\\NeoFlash.Document"
if (Test-Path -LiteralPath $ProgIdKey) {{
    Remove-Item -LiteralPath $ProgIdKey -Recurse -Force -ErrorAction SilentlyContinue
}}
if (Test-Path -LiteralPath $UninstallKey) {{
    Remove-Item -LiteralPath $UninstallKey -Recurse -Force -ErrorAction SilentlyContinue
}}

if ($TargetExists) {{
    $ScriptParent = [System.IO.Path]::GetFullPath($PSScriptRoot).TrimEnd('\\', '/')
    $NormalizedTarget = $TargetDir.TrimEnd('\\', '/')
    if ($ScriptParent.StartsWith($NormalizedTarget, [System.StringComparison]::OrdinalIgnoreCase)) {{
        $env:NEOFLASH_UNINSTALL_TARGET = $TargetDir
        $DeferredCleanup = 'Start-Sleep -Milliseconds 1200; $t = $env:NEOFLASH_UNINSTALL_TARGET; if (-not [string]::IsNullOrWhiteSpace($t) -and (Test-Path -LiteralPath (Join-Path $t ''BUILD_METADATA.json'')) -and (Test-Path -LiteralPath (Join-Path $t ''PACKAGE-SHA256SUMS.txt''))) {{ Remove-Item -LiteralPath $t -Recurse -Force -ErrorAction SilentlyContinue }}'
        Start-Process -FilePath "powershell.exe" -ArgumentList @("-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", $DeferredCleanup) -WorkingDirectory ([System.IO.Path]::GetTempPath()) -WindowStyle Hidden | Out-Null
    }} else {{
        Remove-Item -LiteralPath $TargetDir -Recurse -Force
    }}
}}

if (-not $Quiet) {{
    Write-Output "NeoFlash uninstalled from $TargetDir (user settings in %APPDATA%\\NeoFlash were preserved)."
}}
"""


def write_windows_user_installer_scripts(
    stage_dir: Path, version: str, build_number: int
) -> tuple[Path, Path]:
    install_path = stage_dir / "Install-NeoFlash.ps1"
    uninstall_path = stage_dir / "Uninstall-NeoFlash.ps1"
    install_path.write_text(
        render_windows_install_script(version, build_number),
        encoding="utf-8",
        newline="\n",
    )
    uninstall_path.write_text(
        render_windows_uninstall_script(version),
        encoding="utf-8",
        newline="\n",
    )
    return install_path, uninstall_path


def write_unsigned_windows_bundle_provenance(
    stage_dir: Path,
    *,
    version: str,
    commit: str,
    build_number: int,
    profile: str,
) -> Path:
    provenance = {
        "authenticode": {
            "credential_source": "none",
            "file_digest_algorithm": None,
            "signed": False,
            "signed_binaries": [],
            "timestamp_digest_algorithm": None,
            "timestamp_url": None,
            "verified": False,
            "verify_policy": None,
        },
        "build_number": build_number,
        "commit": commit,
        "platform": "windows-x64",
        "profile": profile,
        "schema_version": 1,
        "version": version,
    }
    _assert_no_provenance_secrets(provenance)
    out = stage_dir / "BUNDLE-PROVENANCE.json"
    out.write_text(canonical_json(provenance), encoding="utf-8", newline="\n")
    return out


def collect_windows_signable_binaries(stage_dir: Path) -> list[Path]:
    """Return deterministic list of Windows PE binaries in ``stage_dir`` requiring Authenticode."""
    editor_exe = stage_dir / "neoflash-editor.exe"
    require_file(editor_exe, "staged NeoFlash Windows executable")
    targets = [editor_exe]
    media_dir = stage_dir / "media"
    if media_dir.is_dir():
        for sub in ("bin", "lib"):
            cand_dir = media_dir / sub
            if cand_dir.is_dir():
                for item in sorted(cand_dir.rglob("*"), key=lambda p: p.as_posix()):
                    if item.is_file() and item.suffix.lower() in (".exe", ".dll"):
                        targets.append(item)
    return targets


def record_windows_authenticode_signing(
    stage_dir: Path,
    *,
    credential_source: str,
    timestamp_url: str,
    pre_hashes: Mapping[str, str],
    cert_sha1: str | None = None,
    signtool_version: str | None = None,
) -> dict[str, Any]:
    """Refresh media hashes after Authenticode signing and emit secret-free BUNDLE-PROVENANCE.json."""
    if credential_source not in ("cert_store_sha1", "pfx_file"):
        raise PortablePackageError(f"invalid Authenticode credential_source: {credential_source!r}")
    if cert_sha1 is not None and not re.fullmatch(r"[0-9a-fA-F]{40}", cert_sha1):
        raise PortablePackageError("invalid cert_sha1 for BUNDLE-PROVENANCE.json")
    parsed_ts = urlparse(timestamp_url)
    if (
        parsed_ts.scheme not in ("http", "https")
        or not parsed_ts.hostname
        or parsed_ts.username is not None
        or parsed_ts.password is not None
    ):
        raise PortablePackageError(f"unsafe timestamp_url for provenance: {timestamp_url!r}")

    build_meta = load_json(stage_dir / "BUILD_METADATA.json", "staged BUILD_METADATA.json")
    targets = collect_windows_signable_binaries(stage_dir)
    signed_records: list[dict[str, str]] = []
    media_post_hashes: dict[str, str] = {}

    for binary in targets:
        rel = binary.relative_to(stage_dir).as_posix()
        if rel not in pre_hashes or not re.fullmatch(r"[0-9a-f]{64}", pre_hashes[rel]):
            raise PortablePackageError(f"missing pre-signing SHA-256 record for {rel}")
        if not has_pe64_authenticode_table(binary, f"signed {rel}"):
            raise PortablePackageError(
                f"Authenticode certificate table missing after signing: {binary}"
            )
        post_sha = sha256_file(binary)
        signed_records.append(
            {
                "path": rel,
                "pre_sign_sha256": pre_hashes[rel],
                "sha256": post_sha,
            }
        )
        if rel.startswith("media/"):
            media_post_hashes[rel.removeprefix("media/")] = post_sha

    media_root = stage_dir / "media"
    sbom_path = media_root / "provenance" / "media-sbom.json"
    sums_path = media_root / "provenance" / "SHA256SUMS.txt"
    sbom = load_json(sbom_path, "staged bundled media SBOM")
    platform_pins = PINS["assets"]["windows-x64"]
    expected_upstream = {
        "bin/ffmpeg.exe": platform_pins["ffmpeg_sha256"],
        "bin/ffprobe.exe": platform_pins["ffprobe_sha256"],
    }
    for record in sbom.get("executables", []):
        rel_media = safe_relative_path(record.get("relative_path", "")).as_posix()
        upstream = pre_hashes.get(f"media/{rel_media}")
        if upstream != expected_upstream.get(rel_media):
            raise PortablePackageError(
                f"pre-signing hash for media/{rel_media} did not match pinned upstream BtbN bytes"
            )
        record["upstream_sha256"] = upstream
        record["sha256"] = media_post_hashes[rel_media]
    sbom["authenticode_signed"] = True
    sbom_path.write_text(canonical_json(sbom), encoding="utf-8", newline="\n")

    sums_lines = [
        f"{digest}  {rel_media}"
        for rel_media, digest in sorted(media_post_hashes.items())
    ]
    sums_path.write_text("\n".join(sums_lines) + "\n", encoding="utf-8", newline="\n")

    provenance: dict[str, Any] = {
        "authenticode": {
            "certificate_sha1": cert_sha1.upper() if cert_sha1 else None,
            "credential_source": credential_source,
            "file_digest_algorithm": "SHA256",
            "signed": True,
            "signed_binaries": signed_records,
            "signtool_version": signtool_version,
            "timestamp_digest_algorithm": "SHA256",
            "timestamp_url": timestamp_url,
            "verified": True,
            "verify_policy": "signtool verify /pa /v",
        },
        "build_number": build_meta["build_number"],
        "commit": build_meta["commit"],
        "platform": "windows-x64",
        "profile": build_meta["profile"],
        "schema_version": 1,
        "version": build_meta["version"],
    }
    _assert_no_provenance_secrets(provenance)
    (stage_dir / "BUNDLE-PROVENANCE.json").write_text(
        canonical_json(provenance), encoding="utf-8", newline="\n"
    )
    return provenance


def load_json(path: Path, label: str) -> dict[str, Any]:
    require_file(path, label)
    try:
        value = json.loads(path.read_text(encoding="utf-8-sig"))
    except (OSError, UnicodeError, json.JSONDecodeError) as error:
        raise PortablePackageError(f"invalid {label} {path}: {error}") from error
    if not isinstance(value, dict):
        raise PortablePackageError(f"{label} must be a JSON object: {path}")
    return value


def validate_rust_licenses(root: Path) -> None:
    manifest_path = root / "rust-dependency-licenses.json"
    manifest = load_json(manifest_path, "Rust dependency license manifest")
    packages = manifest.get("packages")
    if not isinstance(packages, list) or not packages:
        raise PortablePackageError("Rust dependency license manifest has no packages")
    if manifest.get("package_count") != len(packages):
        raise PortablePackageError("Rust dependency license package count does not match")
    evidence_hashes: dict[str, str] = {}
    for package in packages:
        if not isinstance(package, dict):
            raise PortablePackageError("Rust dependency license package entry is invalid")
        identity = f"{package.get('name', '?')} {package.get('version', '?')}"
        evidence = package.get("license_evidence")
        if not isinstance(evidence, list) or not evidence:
            raise PortablePackageError(f"Rust package {identity} has no license evidence")
        for entry in evidence:
            if not isinstance(entry, dict):
                raise PortablePackageError(f"Rust package {identity} has invalid evidence")
            relative = (
                entry.get("bundle_path")
                or entry.get("bundled_path")
                or entry.get("relative_path")
            )
            expected = entry.get("sha256")
            size = entry.get("bytes")
            if (
                not isinstance(relative, str)
                or not isinstance(expected, str)
                or not re.fullmatch(r"[0-9a-f]{64}", expected)
                or not isinstance(size, int)
                or size <= 0
            ):
                raise PortablePackageError(f"Rust package {identity} evidence is incomplete")
            normalized = safe_relative_path(relative).as_posix()
            previous = evidence_hashes.setdefault(normalized, expected)
            if previous != expected:
                raise PortablePackageError(
                    f"Rust package {identity} has conflicting shared license evidence"
                )
            evidence_path = root / normalized
            require_file(evidence_path, f"license evidence for {identity}")
            if evidence_path.stat().st_size != size or sha256_file(evidence_path) != expected:
                raise PortablePackageError(f"Rust package {identity} license hash mismatch")
    require_file(root / "rust-dependency-licenses.md", "Rust dependency license summary")
    expected_files = set(evidence_hashes) | {
        "rust-dependency-licenses.json",
        "rust-dependency-licenses.md",
    }
    actual_files: set[str] = set()
    for path in root.rglob("*"):
        if path.is_symlink():
            raise PortablePackageError(f"Rust license bundle contains a symlink: {path}")
        if path.is_file():
            actual_files.add(path.relative_to(root).as_posix())
    if actual_files != expected_files:
        raise PortablePackageError("Rust license bundle file inventory is incomplete or stale")


def expected_media_names(platform: str) -> tuple[str, str]:
    suffix = ".exe" if platform == "windows-x64" else ""
    return f"ffmpeg{suffix}", f"ffprobe{suffix}"


def validate_component_licenses(root: Path) -> dict[str, Any]:
    manifest_path = root / "component-license-manifest.json"
    manifest = load_json(manifest_path, "portable media component license manifest")
    expected_repo = PINS["btbn_build_repository"]
    if (
        manifest.get("btbn_build_commit") != expected_repo["commit"]
        or manifest.get("ffmpeg_commit") != PINS["ffmpeg"]["commit"]
        or manifest.get("build_variant") != PINS["build_variant"]
    ):
        raise PortablePackageError("component license manifest does not match pinned media inputs")
    components = manifest.get("components")
    if not isinstance(components, list) or not components:
        raise PortablePackageError("component license manifest has no components")
    source_hashes: dict[str, str] = {}
    evidence_paths: set[str] = set()
    for component in components:
        if not isinstance(component, dict):
            raise PortablePackageError("component license entry is invalid")
        name = component.get("component")
        source_path = component.get("source_path")
        source_sha = component.get("source_sha256")
        evidence = component.get("license_evidence")
        if (
            not isinstance(name, str)
            or not isinstance(source_path, str)
            or not isinstance(source_sha, str)
            or not re.fullmatch(r"[0-9a-f]{64}", source_sha)
            or not isinstance(evidence, list)
            or not evidence
        ):
            raise PortablePackageError("component license entry is incomplete")
        safe_source = safe_relative_path(source_path).as_posix()
        if safe_source in source_hashes:
            raise PortablePackageError(f"duplicate component license source {safe_source}")
        source_hashes[safe_source] = source_sha
        for record in evidence:
            if not isinstance(record, dict):
                raise PortablePackageError(f"invalid license evidence for {name}")
            relative = record.get("path")
            expected = record.get("sha256")
            size = record.get("bytes")
            if (
                not isinstance(relative, str)
                or not isinstance(expected, str)
                or not isinstance(size, int)
                or size <= 0
            ):
                raise PortablePackageError(f"incomplete license evidence for {name}")
            evidence_path = root / safe_relative_path(relative)
            normalized_evidence = safe_relative_path(relative).as_posix()
            if normalized_evidence in evidence_paths:
                raise PortablePackageError(f"duplicate component license evidence {relative}")
            evidence_paths.add(normalized_evidence)
            require_file(evidence_path, f"component license evidence for {name}")
            if evidence_path.stat().st_size != size or sha256_file(evidence_path) != expected:
                raise PortablePackageError(f"component license evidence mismatch for {name}")
    file_hashes = {
        path.relative_to(root).as_posix(): sha256_file(path)
        for path in sorted(root.rglob("*"))
        if path.is_file()
    }
    if set(file_hashes) != evidence_paths | {"component-license-manifest.json"}:
        raise PortablePackageError("component license file inventory is incomplete or stale")
    return {
        "manifest_sha256": sha256_file(manifest_path),
        "source_hashes": source_hashes,
        "file_hashes": file_hashes,
    }


def validate_media_root(
    root: Path,
    platform: str,
    *,
    authenticode_provenance: dict[str, Any] | None = None,
) -> dict[str, Any]:
    ffmpeg_name, ffprobe_name = expected_media_names(platform)
    ffmpeg = root / "bin" / ffmpeg_name
    ffprobe = root / "bin" / ffprobe_name
    check_binary_magic(ffmpeg, platform, "bundled ffmpeg")
    check_binary_magic(ffprobe, platform, "bundled ffprobe")
    if platform == "linux-x64":
        for helper in (ffmpeg, ffprobe):
            if not helper.stat().st_mode & stat.S_IXUSR:
                raise PortablePackageError(f"bundled helper is not executable: {helper}")

    licenses = root / "licenses"
    if not licenses.is_dir() or not any(path.is_file() for path in licenses.rglob("*")):
        raise PortablePackageError("bundled media license directory is missing or empty")
    require_file(
        licenses / "README-CORRESPONDING-SOURCE.txt",
        "bundled media corresponding-source notice",
    )
    if (
        sha256_file(licenses / "FFmpeg-COPYING.GPLv3.txt")
        != PINS["ffmpeg"]["license_sha256"]
        or sha256_file(licenses / "BtbN-FFmpeg-Builds-LICENSE.txt")
        != PINS["btbn_build_repository"]["license_sha256"]
    ):
        raise PortablePackageError("required pinned FFmpeg/BtbN license text is missing or changed")
    component_license_info = validate_component_licenses(licenses / "components")

    provenance = root / "provenance"
    sums_path = provenance / "SHA256SUMS.txt"
    sbom_path = provenance / "media-sbom.json"
    sums = parse_sha_manifest(
        sums_path.read_text(encoding="utf-8") if sums_path.is_file() else "",
        str(sums_path),
    )
    sbom = load_json(sbom_path, "bundled media SBOM")
    platform_pins = PINS["assets"][platform]
    expected_repo = PINS["btbn_build_repository"]
    expected_asset_url = (
        "https://github.com/BtbN/FFmpeg-Builds/releases/download/"
        f"{expected_repo['release_tag']}/{platform_pins['name']}"
    )
    expected_build_url = (
        "https://github.com/BtbN/FFmpeg-Builds/archive/"
        f"{expected_repo['commit']}.tar.gz"
    )
    if (
        sbom.get("platform") != platform
        or sbom.get("build_variant") != PINS["build_variant"]
        or sbom.get("ffmpeg_commit") != PINS["ffmpeg"]["commit"]
        or sbom.get("binary_asset")
        != {
            "name": platform_pins["name"],
            "sha256": platform_pins["sha256"],
            "url": expected_asset_url,
        }
        or sbom.get("build_repository")
        != {
            "commit": expected_repo["commit"],
            "sha256": expected_repo["archive_sha256"],
            "url": expected_build_url,
        }
    ):
        raise PortablePackageError("bundled media SBOM does not match canonical pinned inputs")
    records: list[dict[str, Any]] = []
    for key in ("executables", "libraries"):
        entries = sbom.get(key, [])
        if not isinstance(entries, list):
            raise PortablePackageError(f"bundled media SBOM field {key!r} is invalid")
        for entry in entries:
            if not isinstance(entry, dict):
                raise PortablePackageError(f"bundled media SBOM field {key!r} has invalid entry")
            records.append(entry)

    by_path: dict[str, str] = {}
    for record in records:
        raw_path = record.get("relative_path")
        expected = record.get("sha256")
        if not isinstance(raw_path, str) or not isinstance(expected, str):
            raise PortablePackageError("bundled media SBOM record lacks path or SHA-256")
        relative = safe_relative_path(raw_path).as_posix()
        if relative in by_path:
            raise PortablePackageError(f"duplicate bundled media SBOM path {relative!r}")
        payload = root / relative
        require_file(payload, "bundled media payload")
        actual = sha256_file(payload)
        if actual != expected.lower() or sums.get(relative) != actual:
            raise PortablePackageError(f"bundled media hash mismatch for {relative}")
        by_path[relative] = actual

    required = {f"bin/{ffmpeg_name}", f"bin/{ffprobe_name}"}
    if not required.issubset(by_path):
        missing = ", ".join(sorted(required - by_path))
        raise PortablePackageError(f"bundled media SBOM omits required helpers: {missing}")

    binary_payloads: set[str] = set()
    for directory in (root / "bin", root / "lib"):
        if directory.is_dir():
            binary_payloads.update(
                path.relative_to(root).as_posix()
                for path in directory.rglob("*")
                if path.is_file()
            )
    if binary_payloads != set(by_path):
        missing = sorted(binary_payloads - set(by_path))
        stale = sorted(set(by_path) - binary_payloads)
        raise PortablePackageError(
            f"bundled media SBOM/file inventory mismatch; unrecorded={missing}, absent={stale}"
        )
    if set(sums) != set(by_path):
        raise PortablePackageError("bundled media SHA256SUMS inventory is incomplete or stale")
    expected_helper_hashes = {
        f"bin/{ffmpeg_name}": platform_pins["ffmpeg_sha256"],
        f"bin/{ffprobe_name}": platform_pins["ffprobe_sha256"],
    }
    is_signed_win_media = (
        platform == "windows-x64"
        and authenticode_provenance is not None
        and authenticode_provenance.get("signed") is True
        and sbom.get("authenticode_signed") is True
    )
    if is_signed_win_media:
        provenance_by_media: dict[str, dict[str, Any]] = {}
        for item in authenticode_provenance.get("signed_binaries", []):
            if isinstance(item, dict) and str(item.get("path", "")).startswith("media/"):
                provenance_by_media[str(item["path"]).removeprefix("media/")] = item
        for record in sbom.get("executables", []):
            rel = safe_relative_path(record.get("relative_path", "")).as_posix()
            prov_item = provenance_by_media.get(rel)
            if (
                prov_item is None
                or record.get("upstream_sha256") != expected_helper_hashes.get(rel)
                or prov_item.get("pre_sign_sha256") != expected_helper_hashes.get(rel)
                or prov_item.get("sha256") != by_path.get(rel)
                or not has_pe64_authenticode_table(root / rel, f"signed media helper {rel}")
            ):
                raise PortablePackageError(
                    f"signed bundled helper provenance mismatch for media/{rel}"
                )
    elif by_path != expected_helper_hashes:
        raise PortablePackageError("bundled helpers do not match the pinned BtbN release bytes")
    expected_version = PINS["ffmpeg"]["version"]
    for record in sbom.get("executables", []):
        if (
            record.get("version") != expected_version
            or record.get("source_commit") != PINS["ffmpeg"]["commit"]
            or record.get("license") != "GPL-3.0-or-later"
        ):
            raise PortablePackageError("bundled helper identity does not match canonical pins")
    if sbom.get("libraries") != []:
        raise PortablePackageError(
            "pinned portable media profile must not contain bundled shared-library payloads"
        )
    expected_files = set(by_path) | {
        "licenses/FFmpeg-COPYING.GPLv3.txt",
        "licenses/BtbN-FFmpeg-Builds-LICENSE.txt",
        "licenses/README-CORRESPONDING-SOURCE.txt",
        "provenance/SHA256SUMS.txt",
        "provenance/media-sbom.json",
    }
    expected_files.update(
        f"licenses/components/{relative}"
        for relative in component_license_info["file_hashes"]
    )
    actual_files: set[str] = set()
    for path in root.rglob("*"):
        if path.is_symlink():
            raise PortablePackageError(f"bundled media root contains a symlink: {path}")
        if path.is_file():
            actual_files.add(path.relative_to(root).as_posix())
    if actual_files != expected_files:
        raise PortablePackageError("bundled media root file inventory is incomplete or stale")
    return component_license_info


def read_tar_member_bounded(
    archive: tarfile.TarFile,
    member: tarfile.TarInfo,
    label: str,
) -> bytes:
    if member.size <= 0 or member.size > MAX_MANIFEST_BYTES:
        raise PortablePackageError(f"{label} is empty or exceeds the size limit")
    handle = archive.extractfile(member)
    if handle is None:
        raise PortablePackageError(f"could not read {label}")
    data = handle.read(MAX_MANIFEST_BYTES + 1)
    if len(data) != member.size or len(data) > MAX_MANIFEST_BYTES:
        raise PortablePackageError(f"{label} changed size while reading")
    return data


def sha256_tar_member(archive: tarfile.TarFile, member: tarfile.TarInfo) -> str:
    handle = archive.extractfile(member)
    if handle is None:
        raise PortablePackageError(f"could not read source member {member.name}")
    digest = hashlib.sha256()
    read_bytes = 0
    for chunk in iter(lambda: handle.read(1024 * 1024), b""):
        digest.update(chunk)
        read_bytes += len(chunk)
    if read_bytes != member.size:
        raise PortablePackageError(f"source member changed size while reading: {member.name}")
    return digest.hexdigest()


def validate_source_archive(path: Path) -> dict[str, Any]:
    require_file(path, "bundled media corresponding-source archive")
    if not path.name.endswith(".tar.xz"):
        raise PortablePackageError("bundled media source archive must be a .tar.xz file")
    try:
        with tarfile.open(path, "r:xz") as archive:
            members = archive.getmembers()
            files: dict[str, tarfile.TarInfo] = {}
            all_names: set[str] = set()
            root_name = "media-corresponding-source"
            for member in members:
                safe = safe_relative_path(member.name)
                normalized = safe.as_posix()
                if normalized in all_names:
                    raise PortablePackageError(f"duplicate source archive member: {normalized}")
                all_names.add(normalized)
                if safe.parts[0] != root_name:
                    raise PortablePackageError(
                        f"source archive contains payload outside {root_name}/: {normalized}"
                    )
                if member.issym() or member.islnk() or member.isdev() or not (
                    member.isfile() or member.isdir()
                ):
                    raise PortablePackageError(
                        f"source archive contains unsupported member type: {normalized}"
                    )
                if member.isfile():
                    if len(safe.parts) == 1:
                        raise PortablePackageError("source archive root must be a directory")
                    relative = PurePosixPath(*safe.parts[1:]).as_posix()
                    files[relative] = member

            if "SHA256SUMS.txt" not in files or "SOURCE-MANIFEST.json" not in files:
                raise PortablePackageError(
                    "source archive must contain root SHA256SUMS.txt and SOURCE-MANIFEST.json"
                )
            sums_data = read_tar_member_bounded(
                archive, files["SHA256SUMS.txt"], "source SHA256SUMS.txt"
            )
            manifest_data = read_tar_member_bounded(
                archive, files["SOURCE-MANIFEST.json"], "source manifest"
            )
            try:
                sums = parse_sha_manifest(sums_data.decode("utf-8"), "source SHA256SUMS.txt")
                source_manifest = json.loads(manifest_data.decode("utf-8"))
            except (UnicodeError, json.JSONDecodeError) as error:
                raise PortablePackageError(f"invalid source archive manifest: {error}") from error
            if not isinstance(source_manifest, dict):
                raise PortablePackageError("source manifest must be a JSON object")

            expected_files = set(files) - {"SHA256SUMS.txt"}
            if set(sums) != expected_files:
                raise PortablePackageError("source archive checksum inventory is incomplete or stale")
            actual_hashes: dict[str, str] = {}
            for relative, expected in sums.items():
                actual = sha256_tar_member(archive, files[relative])
                if actual != expected:
                    raise PortablePackageError(f"source archive hash mismatch for {relative}")
                actual_hashes[relative] = actual
            archived_docker_mounts: dict[str, list[str]] = {}
            for docker_name in PINS["generated_dockerfiles"]:
                docker_path = f"release-build-scripts/btbn-generated/{docker_name}"
                if docker_path not in files:
                    raise PortablePackageError(f"source archive lacks {docker_name}")
                docker_text = read_tar_member_bounded(
                    archive, files[docker_path], f"generated Dockerfile {docker_name}"
                ).decode("utf-8")
                parsed = sorted(set(CACHE_REFERENCE.findall(docker_text)))
                raw = set(re.findall(r"\.cache/downloads/([^,\"\s]+)", docker_text))
                if not parsed or raw != set(parsed):
                    raise PortablePackageError(
                        f"generated Dockerfile source mounts are not exact for {docker_name}"
                    )
                if any("fdk-aac" in item.lower() for item in parsed):
                    raise PortablePackageError(
                        f"nonfree-only fdk-aac entered GPL source inventory: {docker_name}"
                    )
                archived_docker_mounts[docker_name] = parsed
    except (OSError, tarfile.TarError) as error:
        raise PortablePackageError(f"invalid bundled media source archive: {error}") from error

    expected_repo = PINS["btbn_build_repository"]
    if (
        source_manifest.get("btbn_build_commit") != expected_repo["commit"]
        or source_manifest.get("btbn_release_tag") != expected_repo["release_tag"]
        or source_manifest.get("build_variant") != PINS["build_variant"]
        or source_manifest.get("ffmpeg_commit") != PINS["ffmpeg"]["commit"]
    ):
        raise PortablePackageError("source manifest does not match canonical pinned inputs")
    source_records = source_manifest.get("source_files")
    if not isinstance(source_records, list) or not source_records:
        raise PortablePackageError("source manifest has no source file inventory")
    recorded: dict[str, tuple[str, int]] = {}
    for record in source_records:
        if not isinstance(record, dict):
            raise PortablePackageError("source manifest file record is invalid")
        relative = record.get("path")
        digest = record.get("sha256")
        size = record.get("bytes")
        if (
            not isinstance(relative, str)
            or not isinstance(digest, str)
            or not isinstance(size, int)
            or size <= 0
        ):
            raise PortablePackageError("source manifest file record is incomplete")
        relative = safe_relative_path(relative).as_posix()
        if relative in recorded:
            raise PortablePackageError(f"duplicate source manifest path {relative}")
        recorded[relative] = (digest, size)
    expected_recorded = set(files) - {"SHA256SUMS.txt", "SOURCE-MANIFEST.json"}
    if set(recorded) != expected_recorded:
        raise PortablePackageError("source manifest file inventory is incomplete or stale")
    for relative, (digest, size) in recorded.items():
        if actual_hashes.get(relative) != digest or files[relative].size != size:
            raise PortablePackageError(f"source manifest record mismatch for {relative}")

    dockerfiles = source_manifest.get("generated_dockerfiles")
    if not isinstance(dockerfiles, list):
        raise PortablePackageError("source manifest lacks generated Dockerfile inventory")
    docker_by_name: dict[str, dict[str, Any]] = {}
    selected_mounts: set[str] = set()
    for record in dockerfiles:
        if not isinstance(record, dict) or not isinstance(record.get("name"), str):
            raise PortablePackageError("generated Dockerfile record is invalid")
        name = record["name"]
        if name in docker_by_name:
            raise PortablePackageError(f"duplicate generated Dockerfile record {name}")
        docker_by_name[name] = record
        mounts = record.get("source_mounts")
        if not isinstance(mounts, list) or not mounts or not all(
            isinstance(item, str) for item in mounts
        ):
            raise PortablePackageError(f"generated Dockerfile source mounts are invalid for {name}")
        if sorted(mounts) != archived_docker_mounts.get(name):
            raise PortablePackageError(
                f"generated Dockerfile source manifest disagrees with archived content for {name}"
            )
        selected_mounts.update(mounts)
        docker_path = f"release-build-scripts/btbn-generated/{name}"
        if (
            name not in PINS["generated_dockerfiles"]
            or record.get("sha256") != PINS["generated_dockerfiles"][name]
            or actual_hashes.get(docker_path) != record.get("sha256")
        ):
            raise PortablePackageError(f"generated Dockerfile hash mismatch for {name}")
    if set(docker_by_name) != set(PINS["generated_dockerfiles"]):
        raise PortablePackageError("generated Dockerfile set does not match canonical pins")

    build_source = (
        f"components/btbn-ffmpeg-builds/{expected_repo['commit']}/sources/"
        f"FFmpeg-Builds-{expected_repo['commit']}.tar.gz"
    )
    ffmpeg_source = (
        f"components/ffmpeg/{PINS['ffmpeg']['commit']}/sources/"
        f"FFmpeg-{PINS['ffmpeg']['commit']}.tar.gz"
    )
    if actual_hashes.get(build_source) != expected_repo["archive_sha256"]:
        raise PortablePackageError("pinned BtbN build source is missing or changed")
    if actual_hashes.get(ffmpeg_source) != PINS["ffmpeg"]["archive_sha256"]:
        raise PortablePackageError("pinned FFmpeg source is missing or changed")

    component_sources = {
        relative: digest
        for relative, digest in actual_hashes.items()
        if len(PurePosixPath(relative).parts) >= 4
        and PurePosixPath(relative).parts[0] == "components"
        and "sources" in PurePosixPath(relative).parts
    }
    dependency_prefix = (
        f"components/btbn-static-dependencies/{expected_repo['commit']}/sources/"
    )
    dependency_names = {
        PurePosixPath(relative).name
        for relative in component_sources
        if relative.startswith(dependency_prefix)
    }
    if dependency_names != selected_mounts:
        raise PortablePackageError(
            "corresponding-source dependency set does not match generated GPL build inputs"
        )
    pinned_dependency_sources = PINS.get("dependency_sources")
    if not isinstance(pinned_dependency_sources, dict) or set(
        pinned_dependency_sources
    ) != selected_mounts:
        raise PortablePackageError(
            "corresponding-source dependency set does not match pinned dependency_sources"
        )
    for dep_name, dep_spec in pinned_dependency_sources.items():
        dep_rel = f"{dependency_prefix}{dep_name}"
        if (
            not isinstance(dep_spec, dict)
            or actual_hashes.get(dep_rel) != dep_spec.get("sha256")
            or files[dep_rel].size != dep_spec.get("bytes")
        ):
            raise PortablePackageError(
                f"pinned dependency source mismatch for {dep_name}"
            )
    required_families = (
        any(name.startswith("release-build-scripts/") for name in actual_hashes),
        bool(component_sources),
        any("licenses" in PurePosixPath(name).parts for name in actual_hashes),
    )
    if not all(required_families):
        raise PortablePackageError(
            "source archive lacks build scripts, component sources, or component licenses"
        )
    component_license_files = {
        relative.removeprefix("component-licenses/"): digest
        for relative, digest in actual_hashes.items()
        if relative.startswith("component-licenses/")
    }
    if "component-license-manifest.json" not in component_license_files:
        raise PortablePackageError("source archive lacks component license manifest")
    return {
        "component_sources": component_sources,
        "component_license_files": component_license_files,
    }


def copy_tree_exact(source: Path, destination: Path) -> None:
    src_fs = fs_path(source)
    if not src_fs.is_dir():
        raise PortablePackageError(f"required directory does not exist: {source}")
    shutil.copytree(src_fs, fs_path(destination), copy_function=shutil.copy2)


def validate_media_source_pair(
    media_info: dict[str, Any], source_info: dict[str, Any]
) -> None:
    if media_info["source_hashes"] != source_info["component_sources"]:
        raise PortablePackageError(
            "component license/source inventory does not match corresponding source"
        )
    if media_info["file_hashes"] != source_info["component_license_files"]:
        raise PortablePackageError(
            "packaged component license evidence does not match corresponding source"
        )


def stage_package(args: argparse.Namespace) -> None:
    stage_fs = fs_path(args.stage_dir)
    if stage_fs.exists():
        shutil.rmtree(stage_fs)
    stage_fs.mkdir(parents=True)

    check_binary_magic(args.executable, args.platform, "NeoFlash executable")
    if args.platform == "windows-x64":
        audit_windows_pe_imports(args.executable, "NeoFlash executable")
    verify_executable_build_identity(
        args.executable,
        platform=args.platform,
        version=args.version,
        commit=args.commit,
        build_number=args.build_number,
        verify_cli=bool(getattr(args, "verify_executable_cli", False)),
        label="NeoFlash executable",
    )
    require_file(args.runtime_dir / "neoflash_web.js", "web runtime JavaScript")
    require_file(args.runtime_dir / "neoflash_web_bg.wasm", "web runtime WebAssembly")
    validate_media_root(args.media_root, args.platform)
    validate_rust_licenses(args.rust_licenses)

    executable_name = "neoflash-editor.exe" if args.platform == "windows-x64" else "neoflash-editor"
    shutil.copy2(args.executable, args.stage_dir / executable_name)
    if args.platform == "linux-x64":
        (args.stage_dir / executable_name).chmod(0o755)
    copy_tree_exact(args.runtime_dir, args.stage_dir / "runtime")
    copy_tree_exact(args.media_root, args.stage_dir / "media")
    (args.stage_dir / "licenses" / "neoflash").mkdir(parents=True)
    for name in ("LICENSE-MIT", "LICENSE-APACHE"):
        shutil.copy2(args.project_root / name, args.stage_dir / "licenses" / "neoflash" / name)
    copy_tree_exact(args.rust_licenses, args.stage_dir / "licenses" / "rust")
    shutil.copy2(
        args.project_root / "THIRD_PARTY_NOTICES.txt",
        args.stage_dir / "THIRD_PARTY_NOTICES.txt",
    )

    metadata = {
        "build_number": args.build_number,
        "channel": f"{args.platform}-technical-preview",
        "commit": args.commit,
        "name": "NeoFlash",
        "profile": args.profile,
        "target": (
            "x86_64-pc-windows-msvc"
            if args.platform == "windows-x64"
            else "x86_64-unknown-linux-gnu"
        ),
        "version": args.version,
    }
    (args.stage_dir / "BUILD_METADATA.json").write_text(
        canonical_json(metadata), encoding="utf-8", newline="\n"
    )
    notice = f"""NeoFlash {args.version} — Licenses and bundled-media source
========================================================

NeoFlash is free and open-source software licensed under MIT OR Apache-2.0.
The complete NeoFlash license texts are in licenses/neoflash/.

Third-party notices are in THIRD_PARTY_NOTICES.txt. Exact Rust dependency
license records and evidence are in licenses/rust/. Bundled FFmpeg/FFprobe
notices, provenance and hashes are in media/licenses/ and media/provenance/.

The complete, hash-verified corresponding source for the shipped media helpers
is distributed beside this archive as:

  {args.source_output.name}

Verify both artifacts with {args.checksum_file.name}.
"""
    (args.stage_dir / "LICENSES-AND-SOURCE.txt").write_text(
        notice, encoding="utf-8", newline="\n"
    )
    if args.platform == "windows-x64":
        write_windows_user_installer_scripts(args.stage_dir, args.version, args.build_number)
        write_unsigned_windows_bundle_provenance(
            args.stage_dir,
            version=args.version,
            commit=args.commit,
            build_number=args.build_number,
            profile=args.profile,
        )
        run_guide = f"""NeoFlash {args.version} — Windows x64 Technical Preview
============================================================

Run neoflash-editor.exe directly for portable use, or run Install-NeoFlash.ps1
in PowerShell to install NeoFlash per-user under %LOCALAPPDATA%\\Programs\\NeoFlash
(with Start Menu shortcut, .nflash file association, and Windows Installed apps
entry — no Administrator / UAC elevation required). Run Uninstall-NeoFlash.ps1
or uninstall from Windows Settings > Apps > Installed apps at any time.

Provenance and Authenticode signing status are recorded in BUNDLE-PROVENANCE.json.

Ordinary Test Movie and the private-pipe interactive script debugger (using an
installed Chrome, Chromium, or Microsoft Edge browser without opening any TCP
port) are included. The compatible build is produced on Windows Server 2022;
final acceptance on an actual Windows 11 x64 machine remains part of the preview
test.

All application and media license texts are already included. The complete
media corresponding-source archive and {args.checksum_file.name} are supplied
beside this ZIP; users do not need to search for licenses themselves.
"""
    else:
        run_guide = f"""NeoFlash {args.version} — Linux x64 Technical Preview
==========================================================

On Ubuntu 24.04 x64 install the .deb with sudo apt install ./neoflash_*.deb,
then open NeoFlash from the applications menu or run neoflash. To uninstall,
run sudo apt remove neoflash. With the portable tar.gz, extract it and run
./neoflash-editor from this directory. Both packages support X11 and Wayland,
using Vulkan first and GLES as the fallback.

The editor uses normal system runtime libraries, including glibc, the desktop
X11/Wayland stack and ALSA. Bundled FFmpeg/FFprobe use the BtbN
static-dependency GPL profile but still require the normal glibc system
runtime; the package does not claim fully static Linux executables.

All application and media license texts are already included. The complete
media corresponding-source archive and {args.checksum_file.name} are supplied
beside these packages; users do not need to search for licenses themselves.
"""
    (args.stage_dir / "README.txt").write_text(
        run_guide, encoding="utf-8", newline="\n"
    )


def iter_stage_files(stage_dir: Path) -> Iterable[Path]:
    return sorted(
        (
            path
            for path in stage_dir.rglob("*")
            if path.is_file() and path.name != "PACKAGE-SHA256SUMS.txt"
        ),
        key=lambda path: path.relative_to(stage_dir).as_posix(),
    )


def validate_staged_package(
    stage_dir: Path,
    platform: str,
    *,
    verify_cli: bool = False,
) -> dict[str, Any]:
    executable_name = "neoflash-editor.exe" if platform == "windows-x64" else "neoflash-editor"
    check_binary_magic(stage_dir / executable_name, platform, "staged NeoFlash executable")
    build_meta = load_json(stage_dir / "BUILD_METADATA.json", "build metadata")
    meta_ver = build_meta.get("version")
    meta_commit = build_meta.get("commit")
    meta_build = build_meta.get("build_number")
    if (
        not isinstance(meta_ver, str)
        or not isinstance(meta_commit, str)
        or type(meta_build) is not int
        or meta_build < 1
    ):
        raise PortablePackageError("BUILD_METADATA.json lacks valid version, commit, or build_number")
    verify_executable_build_identity(
        stage_dir / executable_name,
        platform=platform,
        version=meta_ver,
        commit=meta_commit,
        build_number=meta_build,
        verify_cli=verify_cli,
        label="staged NeoFlash executable",
    )
    authenticode_info: dict[str, Any] | None = None
    if platform == "windows-x64":
        audit_windows_pe_imports(stage_dir / executable_name, "staged NeoFlash executable")
        require_file(stage_dir / "Install-NeoFlash.ps1", "Windows per-user installer script")
        require_file(stage_dir / "Uninstall-NeoFlash.ps1", "Windows per-user uninstaller script")
        bundle_prov = load_json(stage_dir / "BUNDLE-PROVENANCE.json", "Windows BUNDLE-PROVENANCE.json")
        _assert_no_provenance_secrets(bundle_prov)
        auth = bundle_prov.get("authenticode")
        if not isinstance(auth, dict) or not isinstance(auth.get("signed"), bool):
            raise PortablePackageError("BUNDLE-PROVENANCE.json lacks valid authenticode metadata")
        if auth["signed"]:
            if auth.get("verified") is not True or not has_pe64_authenticode_table(
                stage_dir / executable_name, "signed NeoFlash executable"
            ):
                raise PortablePackageError(
                    "BUNDLE-PROVENANCE.json claims signed=true, but NeoFlash executable lacks verified Authenticode table"
                )
        authenticode_info = auth
    require_file(stage_dir / "runtime" / "neoflash_web.js", "staged runtime JavaScript")
    require_file(stage_dir / "runtime" / "neoflash_web_bg.wasm", "staged runtime WebAssembly")
    media_info = validate_media_root(
        stage_dir / "media",
        platform,
        authenticode_provenance=authenticode_info,
    )
    validate_rust_licenses(stage_dir / "licenses" / "rust")
    require_file(stage_dir / "LICENSES-AND-SOURCE.txt", "license/source notice")
    require_file(stage_dir / "README.txt", "platform run guide")
    require_file(stage_dir / "BUILD_METADATA.json", "build metadata")
    return media_info


def write_internal_manifest(stage_dir: Path) -> None:
    lines = [
        f"{sha256_file(path)}  {path.relative_to(stage_dir).as_posix()}"
        for path in iter_stage_files(stage_dir)
    ]
    if not lines:
        raise PortablePackageError("portable package staging directory is empty")
    (stage_dir / "PACKAGE-SHA256SUMS.txt").write_text(
        "\n".join(lines) + "\n", encoding="utf-8", newline="\n"
    )


def _normalized_archive_file_mode(path: Path) -> int:
    # Windows `os.access(path, os.X_OK)` reports every existing file as executable,
    # whereas `st_mode & stat.S_IXUSR` follows POSIX bits on Unix and executable
    # suffixes (`.exe`/`.bat`/`.cmd`/`.com`) on Windows.
    return 0o755 if (path.stat().st_mode & stat.S_IXUSR) else 0o644


def deterministic_zip(stage_dir: Path, archive_path: Path, root_name: str) -> None:
    root_name = safe_archive_root(root_name)
    stage_dir = fs_path(stage_dir)
    archive_path = fs_path(archive_path)
    archive_path.parent.mkdir(parents=True, exist_ok=True)
    temp = archive_path.with_suffix(archive_path.suffix + ".tmp")
    if temp.exists():
        temp.unlink()
    with zipfile.ZipFile(temp, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for path in sorted(stage_dir.rglob("*"), key=lambda item: item.relative_to(stage_dir).as_posix()):
            if not path.is_file():
                continue
            relative = path.relative_to(stage_dir).as_posix()
            info = zipfile.ZipInfo(f"{root_name}/{relative}", date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            mode = _normalized_archive_file_mode(path)
            info.external_attr = (stat.S_IFREG | mode) << 16
            info.create_system = 3
            with path.open("rb") as source, archive.open(info, "w", force_zip64=True) as output:
                shutil.copyfileobj(source, output, length=1024 * 1024)
    temp.replace(archive_path)


def deterministic_tar_gz(stage_dir: Path, archive_path: Path, root_name: str) -> None:
    root_name = safe_archive_root(root_name)
    stage_dir = fs_path(stage_dir)
    archive_path = fs_path(archive_path)
    archive_path.parent.mkdir(parents=True, exist_ok=True)
    temp = archive_path.with_suffix(archive_path.suffix + ".tmp")
    if temp.exists():
        temp.unlink()
    with temp.open("wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, compresslevel=9, mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode="w") as archive:
                for path in sorted(stage_dir.rglob("*"), key=lambda item: item.relative_to(stage_dir).as_posix()):
                    relative = path.relative_to(stage_dir).as_posix()
                    name = f"{root_name}/{relative}"
                    info = archive.gettarinfo(str(path), arcname=name)
                    info.uid = 0
                    info.gid = 0
                    info.uname = "root"
                    info.gname = "root"
                    info.mtime = DETERMINISTIC_MTIME
                    if info.isfile():
                        info.mode = _normalized_archive_file_mode(path)
                        with path.open("rb") as handle:
                            archive.addfile(info, handle)
                    elif info.isdir():
                        info.mode = 0o755
                        archive.addfile(info)
                    else:
                        raise PortablePackageError(f"unsupported staged file type: {path}")
    temp.replace(archive_path)


def _link_or_copy_file(source: Path, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.unlink(missing_ok=True)
    try:
        os.link(source, dest)
    except OSError:
        shutil.copyfile(source, dest)


def promote_staged_files(
    staged_pairs: list[tuple[Path, Path]],
    *,
    retire_existing: Iterable[Path] = (),
) -> None:
    """Atomically promote ``(staged_temp, final_dest)`` pairs with backup and rollback."""
    if not staged_pairs:
        raise PortablePackageError("no staged files provided for promotion")
    seen_dests: set[Path] = set()
    for staged, dest in staged_pairs:
        require_file(staged, f"staged output for {dest.name}")
        resolved_dest = dest.resolve()
        if resolved_dest in seen_dests:
            raise PortablePackageError(f"duplicate promotion destination: {dest}")
        seen_dests.add(resolved_dest)
        dest.parent.mkdir(parents=True, exist_ok=True)

    token = uuid.uuid4().hex
    backed_up: list[tuple[Path, Path]] = []
    installed: list[Path] = []
    try:
        for idx, (_staged, dest) in enumerate(staged_pairs):
            if dest.exists() or dest.is_symlink():
                if dest.is_dir() and not dest.is_symlink():
                    raise PortablePackageError(f"refusing to overwrite directory with file: {dest}")
                backup = dest.parent / f".{dest.name}.backup-{token}-{idx}"
                backup.unlink(missing_ok=True)
                os.replace(dest, backup)
                backed_up.append((backup, dest))

        for idx, extra in enumerate(retire_existing):
            if extra.resolve() in seen_dests:
                continue
            if extra.exists() or extra.is_symlink():
                if extra.is_dir() and not extra.is_symlink():
                    continue
                backup = extra.parent / f".{extra.name}.retire-{token}-{idx}"
                backup.unlink(missing_ok=True)
                os.replace(extra, backup)
                backed_up.append((backup, extra))

        for staged, dest in staged_pairs:
            _replace_file(staged, dest)
            installed.append(dest)
    except Exception:
        for installed_dest in reversed(installed):
            try:
                installed_dest.unlink(missing_ok=True)
            except OSError:
                pass
        for backup, orig_dest in reversed(backed_up):
            try:
                if backup.exists() or backup.is_symlink():
                    os.replace(backup, orig_dest)
            except OSError:
                pass
        for staged, _dest in staged_pairs:
            try:
                staged.unlink(missing_ok=True)
            except OSError:
                pass
        raise

    for backup, _orig_dest in backed_up:
        try:
            backup.unlink(missing_ok=True)
        except OSError:
            pass


def promote_release_directory(
    staged_out_dir: Path,
    dist_dir: Path,
    *,
    checksum_name: str,
) -> list[Path]:
    """Verify a complete staged platform release directory and promote it into ``dist_dir``."""
    if not staged_out_dir.is_dir():
        raise PortablePackageError(f"staged output directory does not exist: {staged_out_dir}")
    checksum_src = staged_out_dir / checksum_name
    require_file(checksum_src, "staged external checksum manifest")
    sums = parse_sha_manifest(checksum_src.read_text(encoding="utf-8"), str(checksum_src))
    actual_files = {
        item.name
        for item in staged_out_dir.iterdir()
        if item.is_file() and item.name != checksum_name and not item.name.startswith(".")
    }
    if set(sums) != actual_files:
        raise PortablePackageError(
            f"staged output directory inventory {sorted(actual_files)} disagrees with {checksum_name} {sorted(sums)}"
        )
    for rel_name, expected_sha in sums.items():
        candidate = staged_out_dir / rel_name
        if sha256_file(candidate) != expected_sha:
            raise PortablePackageError(f"staged artifact hash mismatch before promotion: {rel_name}")

    dist_dir.mkdir(parents=True, exist_ok=True)
    token = uuid.uuid4().hex
    staged_pairs: list[tuple[Path, Path]] = []
    ordered_names = sorted(sums) + [checksum_name]
    try:
        for idx, name in enumerate(ordered_names):
            src = staged_out_dir / name
            dst = dist_dir / name
            tmp_in_dist = dist_dir / f".{name}.incoming-{token}-{idx}"
            _link_or_copy_file(src, tmp_in_dist)
            if name.endswith(".AppImage"):
                tmp_in_dist.chmod(0o755)
            staged_pairs.append((tmp_in_dist, dst))

        retire: list[Path] = []
        if any(name.endswith("_amd64.deb") for name in sums):
            retire.extend(sorted(dist_dir.glob("neoflash_*_amd64.deb")))
        promote_staged_files(staged_pairs, retire_existing=retire)
    finally:
        for tmp_in_dist, _dst in staged_pairs:
            tmp_in_dist.unlink(missing_ok=True)

    promoted_sums = parse_sha_manifest(
        (dist_dir / checksum_name).read_text(encoding="utf-8"),
        str(dist_dir / checksum_name),
    )
    for rel_name, expected_sha in promoted_sums.items():
        if sha256_file(dist_dir / rel_name) != expected_sha:
            raise PortablePackageError(f"post-promotion checksum mismatch in dist/: {rel_name}")
    return [dist_dir / name for name in ordered_names]


def finalize_package(args: argparse.Namespace) -> None:
    verify_cli = bool(getattr(args, "verify_executable_cli", False))
    media_info = validate_staged_package(args.stage_dir, args.platform, verify_cli=verify_cli)
    source_info = validate_source_archive(args.media_source_archive)
    validate_media_source_pair(media_info, source_info)
    write_internal_manifest(args.stage_dir)

    args.archive.parent.mkdir(parents=True, exist_ok=True)
    args.source_output.parent.mkdir(parents=True, exist_ok=True)
    args.checksum_file.parent.mkdir(parents=True, exist_ok=True)

    token = uuid.uuid4().hex
    if args.archive.suffix == ".zip":
        staged_archive = args.archive.parent / f".{args.archive.name}.stage-{token}.zip"
    elif args.archive.name.endswith(".tar.gz"):
        staged_archive = args.archive.parent / f".{args.archive.name}.stage-{token}.tar.gz"
    else:
        raise PortablePackageError("portable archive must end in .zip or .tar.gz")
    staged_source = args.source_output.parent / f".{args.source_output.name}.stage-{token}"
    staged_checksum = args.checksum_file.parent / f".{args.checksum_file.name}.stage-{token}"

    try:
        if args.archive.suffix == ".zip":
            deterministic_zip(args.stage_dir, staged_archive, args.package_name)
        else:
            deterministic_tar_gz(args.stage_dir, staged_archive, args.package_name)

        _link_or_copy_file(args.media_source_archive, staged_source)
        lines = [
            f"{sha256_file(staged_archive)}  {args.archive.name}",
            f"{sha256_file(staged_source)}  {args.source_output.name}",
        ]
        staged_checksum.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
        promote_staged_files(
            [
                (staged_archive, args.archive),
                (staged_source, args.source_output),
                (staged_checksum, args.checksum_file),
            ]
        )
    finally:
        for temp_path in (staged_archive, staged_source, staged_checksum):
            temp_path.unlink(missing_ok=True)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action",
        choices=("stage", "record-signing", "finalize", "all", "promote-release", "apply-msix-version"),
    )
    parser.add_argument("--platform", choices=("windows-x64", "linux-x64"))
    parser.add_argument("--project-root", required=True, type=Path)
    parser.add_argument("--version", default="0.1.0-beta.2")
    parser.add_argument("--profile", choices=("release", "debug"), default="release")
    parser.add_argument("--commit")
    parser.add_argument("--build-number", type=int)
    parser.add_argument("--executable", type=Path)
    parser.add_argument("--verify-executable-cli", action="store_true")
    parser.add_argument("--runtime-dir", type=Path)
    parser.add_argument("--media-root", type=Path)
    parser.add_argument("--media-source-archive", type=Path)
    parser.add_argument("--rust-licenses", type=Path)
    parser.add_argument("--stage-dir", type=Path)
    parser.add_argument("--package-name")
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--source-output", type=Path)
    parser.add_argument("--checksum-file", type=Path)
    parser.add_argument("--staged-out-dir", type=Path)
    parser.add_argument("--dist-dir", type=Path)
    parser.add_argument("--checksum-name")
    parser.add_argument("--msix-manifest", type=Path)
    parser.add_argument("--msix-publisher")
    parser.add_argument("--signing-credential-source", choices=("cert_store_sha1", "pfx_file"))
    parser.add_argument("--signing-timestamp-url", default=DEFAULT_WINDOWS_TIMESTAMP_URL)
    parser.add_argument("--signing-pre-hashes", type=Path)
    parser.add_argument("--signing-cert-sha1")
    parser.add_argument("--signtool-version")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    args.project_root = args.project_root.resolve()
    try:
        if args.action == "promote-release":
            if args.staged_out_dir is None or args.dist_dir is None or not args.checksum_name:
                raise PortablePackageError(
                    "promote-release requires --staged-out-dir, --dist-dir, and --checksum-name"
                )
            staged_out = args.staged_out_dir.resolve()
            dist_dir = args.dist_dir.resolve()
            require_output_child(staged_out, args.project_root / "target", "staged output directory")
            if dist_dir != (args.project_root / "dist").resolve():
                require_output_child(dist_dir, args.project_root / "dist", "distribution directory")
            safe_archive_root(args.checksum_name)
            promote_release_directory(staged_out, dist_dir, checksum_name=args.checksum_name)
            print(dist_dir / args.checksum_name)
            return 0

        if args.action == "apply-msix-version":
            if args.msix_manifest is None or args.build_number is None:
                raise PortablePackageError(
                    "apply-msix-version requires --msix-manifest, --version, and --build-number"
                )
            manifest = args.msix_manifest.resolve()
            require_output_child(manifest, args.project_root / "target", "staged MSIX manifest")
            msix_ver = apply_msix_manifest_identity(
                manifest,
                version=args.version,
                build_number=args.build_number,
                publisher=args.msix_publisher,
            )
            print(msix_ver)
            return 0

        required_fields = (
            "platform",
            "commit",
            "build_number",
            "executable",
            "runtime_dir",
            "media_root",
            "media_source_archive",
            "rust_licenses",
            "stage_dir",
            "package_name",
            "archive",
            "source_output",
            "checksum_file",
        )
        missing = [name for name in required_fields if getattr(args, name) is None]
        if missing:
            raise PortablePackageError(f"missing required arguments for {args.action}: {', '.join(missing)}")

        for field in (
            "executable",
            "runtime_dir",
            "media_root",
            "media_source_archive",
            "rust_licenses",
            "stage_dir",
            "archive",
            "source_output",
            "checksum_file",
        ):
            setattr(args, field, getattr(args, field).resolve())
        if args.signing_pre_hashes is not None:
            args.signing_pre_hashes = args.signing_pre_hashes.resolve()

        safe_archive_root(args.package_name)
        allowed_out_roots = (args.project_root / "dist", args.project_root / "target")
        require_output_child(args.stage_dir, args.project_root / "target", "staging directory")
        require_output_child_any(args.archive, allowed_out_roots, "portable archive")
        require_output_child_any(args.source_output, allowed_out_roots, "source archive")
        require_output_child_any(args.checksum_file, allowed_out_roots, "checksum file")
        if args.action in ("stage", "all"):
            stage_package(args)
        if args.action == "record-signing":
            if args.platform != "windows-x64":
                raise PortablePackageError("record-signing is only supported for windows-x64")
            if not args.signing_credential_source or args.signing_pre_hashes is None:
                raise PortablePackageError(
                    "record-signing requires --signing-credential-source and --signing-pre-hashes"
                )
            pre_hashes = load_json(args.signing_pre_hashes, "pre-signing SHA-256 manifest")
            record_windows_authenticode_signing(
                args.stage_dir,
                credential_source=args.signing_credential_source,
                timestamp_url=args.signing_timestamp_url,
                pre_hashes=pre_hashes,
                cert_sha1=args.signing_cert_sha1,
                signtool_version=args.signtool_version,
            )
        if args.action in ("finalize", "all"):
            finalize_package(args)
    except (OSError, PortablePackageError, json.JSONDecodeError) as error:
        print(f"Portable package refused: {error}", file=os.sys.stderr)
        return 1
    print(args.archive if args.action not in ("stage", "record-signing") else args.stage_dir)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

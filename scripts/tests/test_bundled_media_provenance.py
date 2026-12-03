import hashlib
import importlib.util
import json
import os
import shutil
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "bundled-media-provenance.py"
SPEC = importlib.util.spec_from_file_location("bundled_media_provenance", MODULE_PATH)
provenance = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = provenance
SPEC.loader.exec_module(provenance)


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class BundledMediaProvenanceTests(unittest.TestCase):
    def make_fixture(self, root: Path, *, keg_license: bool = False):
        media = root / "media"
        binary = media / "bin" / "ffmpeg"
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"fixture-ffmpeg")

        source_tree = root / "upstream"
        source_tree.mkdir()
        (source_tree / "LICENSE.txt").write_text("Fixture permissive license\n", encoding="utf-8")
        (source_tree / "source.c").write_text("int main(void) { return 0; }\n", encoding="utf-8")
        source_archive = root / "fixture-1.0.tar.gz"
        with tarfile.open(source_archive, "w:gz") as archive:
            archive.add(source_tree, arcname="fixture-1.0")
        source_hash = digest(source_archive)

        media_sbom = {
            "schema_version": 1,
            "executables": [
                {
                    "name": "ffmpeg",
                    "relative_path": "bin/ffmpeg",
                    "version": "1.0",
                    "sha256": digest(binary),
                    "license": "GPL-3.0-or-later",
                    "source_url": source_archive.as_uri(),
                }
            ],
            "libraries": [],
        }
        prov = media / "provenance"
        prov.mkdir()
        (prov / "media-sbom.json").write_text(json.dumps(media_sbom), encoding="utf-8")

        keg = root / "Cellar" / "ffmpeg" / "1.0"
        (keg / ".brew").mkdir(parents=True)
        receipt = {
            "homebrew_version": "test-brew",
            "arch": "arm64",
            "built_as_bottle": True,
            "poured_from_bottle": True,
            "source": {
                "versions": {"stable": "1.0"},
                "path": "/cache/packages.arm64_sequoia.jws.json",
            },
        }
        (keg / "INSTALL_RECEIPT.json").write_text(json.dumps(receipt), encoding="utf-8")
        sbom = {
            "packages": [
                {
                    "SPDXID": "SPDXRef-Archive-ffmpeg-src",
                    "name": "ffmpeg",
                    "versionInfo": "1.0",
                    "licenseConcluded": "GPL-3.0-or-later",
                    "downloadLocation": source_archive.as_uri(),
                    "checksums": [{"algorithm": "SHA256", "checksumValue": source_hash}],
                },
                {
                    "SPDXID": "SPDXRef-Bottle-ffmpeg",
                    "name": "ffmpeg",
                    "versionInfo": "1.0",
                    "licenseConcluded": "GPL-3.0-or-later",
                    "downloadLocation": "https://example.invalid/ffmpeg.bottle.tar.gz",
                    "checksums": [{"algorithm": "SHA256", "checksumValue": "b" * 64}],
                },
            ]
        }
        (keg / "sbom.spdx.json").write_text(json.dumps(sbom), encoding="utf-8")
        (keg / ".brew" / "ffmpeg.rb").write_text(
            'class Ffmpeg < Formula\n  url "' + source_archive.as_uri() + '"\n'
            f'  sha256 "{source_hash}"\n  license "GPL-3.0-or-later"\nend\n',
            encoding="utf-8",
        )
        if keg_license:
            (keg / "COPYING").write_text("GPL fixture\n", encoding="utf-8")
        return media, root / "Cellar"

    def test_builds_complete_deterministic_bundle_and_extracts_missing_keg_license(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, cellar = self.make_fixture(base)
            archives = []
            for run in ("a", "b"):
                parent = base / run
                parent.mkdir()
                output = parent / "corresponding-source"
                archive = parent / "corresponding-source.tar.xz"
                report = provenance.build_provenance(
                    media_root=media,
                    cellar=cellar,
                    cache_dir=base / "cache",
                    output_dir=output,
                    archive_path=archive,
                    allow_download=True,
                )
                self.assertTrue(report["release_ready"], report["missing"])
                self.assertEqual(report["component_count"], 1)
                self.assertEqual(report["staged_file_count"], 1)
                self.assertTrue((output / "manifest.json").is_file())
                self.assertTrue((output / "SHA256SUMS.txt").is_file())
                licenses = list((output / "components" / "ffmpeg" / "1.0" / "licenses").iterdir())
                self.assertTrue(any("LICENSE" in path.name for path in licenses))
                archives.append(digest(archive))
            self.assertEqual(archives[0], archives[1])

    def test_missing_sources_and_license_fail_closed_without_output(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, cellar = self.make_fixture(base)
            output = base / "result"
            report = provenance.build_provenance(
                media_root=media,
                cellar=cellar,
                cache_dir=base / "empty-cache",
                output_dir=output,
                archive_path=None,
                allow_download=False,
            )
            self.assertFalse(report["release_ready"])
            self.assertFalse(output.exists())
            codes = {item["code"] for item in report["missing"]}
            self.assertIn("artifact-not-cached", codes)
            self.assertIn("license-text-missing", codes)

    def test_read_only_audit_finds_license_in_cached_source_archive(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, cellar = self.make_fixture(base)
            report = provenance.build_provenance(
                media_root=media,
                cellar=cellar,
                cache_dir=base / "cache",
                output_dir=None,
                archive_path=None,
                allow_download=True,
            )
            self.assertTrue(report["release_ready"], report["missing"])
            self.assertTrue(
                any(
                    evidence.get("archive_member", "").endswith("LICENSE.txt")
                    for evidence in report["components"][0]["license_evidence"]
                )
            )

    def test_unlisted_staged_binary_refuses_release(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, cellar = self.make_fixture(base, keg_license=True)
            (media / "lib").mkdir()
            (media / "lib" / "libhidden.dylib").write_bytes(b"untracked")
            report = provenance.build_provenance(
                media_root=media,
                cellar=cellar,
                cache_dir=base / "cache",
                output_dir=None,
                archive_path=None,
                allow_download=False,
            )
            self.assertFalse(report["release_ready"])
            self.assertTrue(
                any(
                    item["code"] == "staged-file-unaccounted"
                    and item["path"] == "lib/libhidden.dylib"
                    for item in report["missing"]
                )
            )

    def test_refresh_staged_hashes_updates_signed_bytes_but_refuses_inventory_changes(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, cellar = self.make_fixture(base, keg_license=True)
            binary = media / "bin" / "ffmpeg"
            binary.write_bytes(b"fixture-ffmpeg-after-codesign")
            provenance.refresh_staged_hashes(media)
            sbom = json.loads((media / "provenance" / "media-sbom.json").read_text(encoding="utf-8"))
            self.assertEqual(sbom["executables"][0]["sha256"], digest(binary))
            self.assertIn(digest(binary), (media / "provenance" / "SHA256SUMS.txt").read_text(encoding="utf-8"))
            output = base / "signed-source"
            report = provenance.build_provenance(
                media_root=media,
                cellar=cellar,
                cache_dir=base / "cache",
                output_dir=output,
                archive_path=base / "signed-source.tar.xz",
                allow_download=True,
            )
            self.assertTrue(report["release_ready"], report["missing"])
            manifest = json.loads((output / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(
                manifest["components"][0]["staged_files"][0]["sha256"],
                digest(binary),
            )

            hidden = media / "lib" / "libhidden.dylib"
            hidden.parent.mkdir()
            hidden.write_bytes(b"hidden")
            with self.assertRaisesRegex(ValueError, "inventory changed"):
                provenance.refresh_staged_hashes(media)

    def test_local_payload_audit_checks_bytes_and_checksum_manifest_without_release_sources(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, _ = self.make_fixture(base, keg_license=True)
            ffprobe = media / "bin" / "ffprobe"
            ffprobe.write_bytes(b"fixture-ffprobe")
            sbom_path = media / "provenance" / "media-sbom.json"
            sbom = json.loads(sbom_path.read_text(encoding="utf-8"))
            probe_record = dict(sbom["executables"][0])
            probe_record["relative_path"] = "bin/ffprobe"
            sbom["executables"].append(probe_record)
            sbom_path.write_text(json.dumps(sbom), encoding="utf-8")
            provenance.refresh_staged_hashes(media)

            ready = provenance.audit_local_payload(media)
            self.assertTrue(ready["payload_ready"], ready["missing"])
            self.assertFalse(ready["release_ready"])
            self.assertEqual(ready["scope"], "local-staged-media-payload")

            binary = media / "bin" / "ffmpeg"
            binary.write_bytes(b"fixture-ffmpeg-after-local-audit")
            stale_bytes = provenance.audit_local_payload(media)
            self.assertFalse(stale_bytes["payload_ready"])
            self.assertIn(
                "staged-file-hash-mismatch",
                {item["code"] for item in stale_bytes["missing"]},
            )

            provenance.refresh_staged_hashes(media)
            sums_path = media / "provenance" / "SHA256SUMS.txt"
            sums_path.write_text(f"{'0' * 64}  bin/ffmpeg\n", encoding="utf-8")
            bad_manifest = provenance.audit_local_payload(media)
            self.assertFalse(bad_manifest["payload_ready"])
            self.assertIn(
                "staged-checksum-manifest-mismatch",
                {item["code"] for item in bad_manifest["missing"]},
            )

    def test_local_payload_audit_rejects_coordinated_helper_omission(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, _ = self.make_fixture(base, keg_license=True)
            (media / "bin" / "ffmpeg").unlink()
            sbom_path = media / "provenance" / "media-sbom.json"
            sbom = json.loads(sbom_path.read_text(encoding="utf-8"))
            sbom["executables"] = []
            sbom["libraries"] = []
            sbom_path.write_text(json.dumps(sbom), encoding="utf-8")
            (media / "provenance" / "SHA256SUMS.txt").write_text("", encoding="utf-8")

            report = provenance.audit_local_payload(media)
            self.assertFalse(report["payload_ready"])
            codes = {item["code"] for item in report["missing"]}
            self.assertIn("staged-media-payload-empty", codes)
            self.assertEqual(
                {
                    item["path"]
                    for item in report["missing"]
                    if item["code"] == "required-media-helper-missing"
                },
                {"bin/ffmpeg", "bin/ffprobe"},
            )

    def test_missing_spdx_bottle_uses_only_version_exact_formula_api_tag(self):
        receipt = {"source": {"path": "/cache/packages.arm64_sequoia.jws.json"}}
        exact_info = {
            "versions": {"stable": "1.0"},
            "revision": 0,
            "tap_git_head": "a" * 40,
            "bottle": {
                "stable": {
                    "files": {
                        "arm64_sequoia": {
                            "url": "https://example.invalid/exact.tar.gz",
                            "sha256": "c" * 64,
                        }
                    }
                }
            },
        }
        with mock.patch.object(provenance, "brew_formula_info", return_value=exact_info):
            url, sha, evidence = provenance.resolve_bottle_provenance(
                "fixture", "1.0", receipt, []
            )
        self.assertEqual(url, "https://example.invalid/exact.tar.gz")
        self.assertEqual(sha, "c" * 64)
        self.assertIn("arm64_sequoia", evidence)

        newer_info = dict(exact_info)
        newer_info["versions"] = {"stable": "2.0"}
        with mock.patch.object(provenance, "brew_formula_info", return_value=newer_info):
            self.assertEqual(
                provenance.resolve_bottle_provenance("fixture", "1.0", receipt, []),
                (None, None, "unresolved"),
            )

    def test_full_gate_uses_absolute_brew_with_system_only_path_for_formula_fallback(self):
        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            media, cellar = self.make_fixture(base)
            sbom_path = cellar / "ffmpeg" / "1.0" / "sbom.spdx.json"
            sbom = json.loads(sbom_path.read_text(encoding="utf-8"))
            sbom["packages"] = [
                package
                for package in sbom["packages"]
                if not package["SPDXID"].startswith("SPDXRef-Bottle-")
            ]
            sbom_path.write_text(json.dumps(sbom), encoding="utf-8")

            brew_payload = {
                "formulae": [
                    {
                        "name": "ffmpeg",
                        "versions": {"stable": "1.0"},
                        "revision": 0,
                        "tap_git_head": "a" * 40,
                        "bottle": {
                            "stable": {
                                "files": {
                                    "arm64_sequoia": {
                                        "url": "https://example.invalid/ffmpeg.bottle.tar.gz",
                                        "sha256": "b" * 64,
                                    }
                                }
                            }
                        },
                    }
                ]
            }
            brew_json = base / "formula-info.json"
            brew_json.write_text(json.dumps(brew_payload), encoding="utf-8")
            trusted_brew = base / "trusted-brew"
            trusted_brew.write_text(
                f'#!/bin/sh\nexec /bin/cat "{brew_json}"\n',
                encoding="utf-8",
            )
            trusted_brew.chmod(0o755)

            with mock.patch.dict(
                os.environ,
                {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin"},
            ):
                report = provenance.build_provenance(
                    media_root=media,
                    cellar=cellar,
                    cache_dir=base / "cache",
                    output_dir=base / "corresponding-source",
                    archive_path=base / "corresponding-source.tar.xz",
                    allow_download=True,
                    brew_bin=trusted_brew,
                )

            self.assertTrue(report["release_ready"], report["missing"])
            self.assertEqual(
                report["components"][0]["homebrew"]["bottle_evidence"],
                "formula-api:" + "a" * 40 + ":arm64_sequoia",
            )

    def test_recipe_scanner_keeps_build_resources_and_excludes_test_fixtures(self):
        build = hashlib.sha256(b"build").hexdigest()
        test = hashlib.sha256(b"test").hexdigest()
        recipe = f'''class Fixture < Formula
  resource "compiler-input" do
    url "https://example.invalid/build.tar.gz"
    sha256 "{build}"
  end
  test do
    resource "runtime-fixture" do
      url "https://example.invalid/test.dat"
      sha256 "{test}"
    end
  end
end
'''
        resources, unresolved = provenance.extract_recipe_resources("fixture", recipe)
        self.assertEqual([item.name for item in resources], ["compiler-input"])
        self.assertEqual(unresolved, [])

    def test_recipe_scanner_keeps_pinned_git_resources_and_rejects_unpinned_ones(self):
        recipe = '''class Fixture < Formula
  resource "sjpeg" do
    url "https://example.invalid/sjpeg.git",
        revision: "94e0df6d0f8b44228de5be0ff35efb9f946a13c9"
  end
  resource "unknown" do
    url "https://example.invalid/floating.git"
  end
end
'''
        resources, unresolved = provenance.extract_recipe_resources("fixture", recipe)
        self.assertEqual(len(resources), 1)
        self.assertEqual(resources[0].name, "sjpeg")
        self.assertEqual(resources[0].revision, "94e0df6d0f8b44228de5be0ff35efb9f946a13c9")
        self.assertEqual(unresolved, ["unknown"])

    def test_git_cache_is_rebuilt_from_verified_repository_objects(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            repository = root / "repository"
            repository.mkdir()
            provenance.subprocess.run(["git", "init", "--quiet", str(repository)], check=True)
            provenance.subprocess.run(
                ["git", "-C", str(repository), "config", "user.email", "fixture@example.invalid"],
                check=True,
            )
            provenance.subprocess.run(
                ["git", "-C", str(repository), "config", "user.name", "Fixture"],
                check=True,
            )
            (repository / "LICENSE").write_text("fixture license\n", encoding="utf-8")
            (repository / "source.c").write_text("int fixture;\n", encoding="utf-8")
            provenance.subprocess.run(["git", "-C", str(repository), "add", "."], check=True)
            provenance.subprocess.run(
                ["git", "-C", str(repository), "commit", "--quiet", "-m", "fixture"],
                check=True,
            )
            revision = provenance.subprocess.check_output(
                ["git", "-C", str(repository), "rev-parse", "HEAD"], text=True
            ).strip()
            spec = provenance.ArtifactSpec(
                owner="fixture",
                kind="resource",
                name="fixture-source",
                url=str(repository),
                sha256=None,
                revision=revision,
            )
            cache = root / "cache"
            archive, expected, _ = provenance.fetch_git_source(spec, cache, True)
            self.assertTrue(tarfile.is_tarfile(archive))
            archive.write_bytes(b"forged cache entry")

            rebuilt, actual, _ = provenance.fetch_git_source(spec, cache, False)
            self.assertEqual(actual, expected)
            self.assertTrue(tarfile.is_tarfile(rebuilt))

            shutil.rmtree(repository)
            offline_allow, offline_actual, _ = provenance.fetch_git_source(spec, cache, True)
            self.assertEqual(offline_actual, expected)
            self.assertTrue(tarfile.is_tarfile(offline_allow))

    def test_vanished_non_code_resource_can_be_recovered_only_by_exact_keg_hash(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            keg_resource = root / "keg" / "share" / "model.bin"
            keg_resource.parent.mkdir(parents=True)
            keg_resource.write_bytes(b"exact trained model")
            expected = digest(keg_resource)
            spec = provenance.ArtifactSpec(
                owner="fixture",
                kind="resource",
                name="model",
                url="https://example.invalid/model.bin",
                sha256=expected,
            )
            recovered, actual = provenance.recover_resource_from_keg(
                spec, root / "keg", root / "cache"
            )
            self.assertEqual(actual, expected)
            self.assertEqual(recovered.read_bytes(), b"exact trained model")
            wrong = provenance.ArtifactSpec(
                owner="fixture",
                kind="resource",
                name="model",
                url=spec.url,
                sha256="0" * 64,
            )
            self.assertEqual(
                provenance.recover_resource_from_keg(wrong, root / "keg", root / "other-cache"),
                (None, None),
            )

    def test_license_name_detection_accepts_spdx_files_without_matching_unrelated_gplot(self):
        self.assertTrue(provenance.is_licence_name("LGPL-2.1-or-later.txt"))
        self.assertTrue(provenance.is_licence_name("COPYING.LESSER"))
        self.assertTrue(provenance.is_licence_name("license.md"))
        self.assertFalse(provenance.is_licence_name("gplot.c"))
        self.assertFalse(provenance.is_licence_name("binding-example.jpg"))

    def test_b15_stage_bundle_passes_local_payload_only_audit_without_refresh(self):
        stage_spec = importlib.util.spec_from_file_location(
            "stage_bundled_media_b15", ROOT / "scripts" / "stage-bundled-media.py"
        )
        stage_mod = importlib.util.module_from_spec(stage_spec)
        stage_spec.loader.exec_module(stage_mod)

        def choose_payload(predicate) -> bytes:
            idx = 0
            while True:
                cand = f"payload-{idx}".encode("utf-8")
                if predicate(hashlib.sha256(cand).hexdigest()):
                    return cand
                idx += 1

        # Deliberately pick payloads whose SHA-256 hex digests sort OPPOSITE to
        # their canonical relative paths (bin/ffmpeg, bin/ffprobe, lib/libavcodec.61.dylib)
        # so digest-first vs (relative_path, sha256) ordering would collide.
        ffmpeg_bytes = choose_payload(lambda h: h.startswith("f"))
        ffprobe_bytes = choose_payload(lambda h: h.startswith("8"))
        dylib_bytes = choose_payload(lambda h: h.startswith("1"))

        with tempfile.TemporaryDirectory() as raw:
            base = Path(raw)
            cellar_ffmpeg = base / "Cellar" / "ffmpeg" / "7.1"
            (cellar_ffmpeg / "bin").mkdir(parents=True)
            (cellar_ffmpeg / "lib").mkdir(parents=True)
            (cellar_ffmpeg / "COPYING.GPLv3").write_text("GPLv3\n", encoding="utf-8")
            src_ffmpeg = cellar_ffmpeg / "bin" / "ffmpeg"
            src_ffprobe = cellar_ffmpeg / "bin" / "ffprobe"
            src_dylib = cellar_ffmpeg / "lib" / "libavcodec.61.dylib"
            src_ffmpeg.write_bytes(ffmpeg_bytes)
            src_ffprobe.write_bytes(ffprobe_bytes)
            src_dylib.write_bytes(dylib_bytes)

            dest = base / "staged-media"

            def fake_run_checked(cmd: list[str], env=None) -> str:
                prog = cmd[0]
                if prog == "otool":
                    flag, target = cmd[1], cmd[2]
                    if flag == "-D":
                        if target.endswith(".dylib"):
                            return f"{target}:\n{target}\n"
                        return f"{target}:\n"
                    if flag == "-L":
                        if target in (str(src_ffmpeg), str(src_ffprobe)):
                            return (
                                f"{target}:\n"
                                f"\t{src_dylib} (compatibility version 61.0.0, current version 61.3.100)\n"
                                "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n"
                            )
                        if target == str(src_dylib):
                            return (
                                f"{target}:\n"
                                f"\t{src_dylib} (compatibility version 61.0.0, current version 61.3.100)\n"
                                "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n"
                            )
                        if target.endswith("/bin/ffmpeg") or target.endswith("/bin/ffprobe"):
                            return (
                                f"{target}:\n"
                                "\t@executable_path/../lib/libavcodec.61.dylib (compatibility version 61.0.0, current version 61.3.100)\n"
                                "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n"
                            )
                        return (
                            f"{target}:\n"
                            "\t@loader_path/libavcodec.61.dylib (compatibility version 61.0.0, current version 61.3.100)\n"
                            "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)\n"
                        )
                    if flag == "-l":
                        return f"{target}:\nLoad command 0\n      cmd LC_SEGMENT_64\n"
                if prog in ("install_name_tool", "codesign"):
                    return ""
                if prog.endswith("/bin/ffmpeg") or prog.endswith("/bin/ffprobe"):
                    return "ffmpeg version 7.1\n"
                raise AssertionError(f"Unexpected command: {cmd}")

            with mock.patch.object(stage_mod, "run_checked", side_effect=fake_run_checked):
                stage_mod.stage_bundle(dest, src_ffmpeg, src_ffprobe)

            sums_before = (dest / "provenance" / "SHA256SUMS.txt").read_text(encoding="utf-8")
            rel_order = [
                line.split("  ", 1)[1] for line in sums_before.strip().splitlines()
            ]
            self.assertEqual(
                rel_order,
                ["bin/ffmpeg", "bin/ffprobe", "lib/libavcodec.61.dylib"],
            )

            report_file = base / "local-audit-report.json"
            exit_code = provenance.main(
                [
                    "--media-root",
                    str(dest),
                    "--local-payload-only",
                    "--report",
                    str(report_file),
                ]
            )
            report = json.loads(report_file.read_text(encoding="utf-8"))
            self.assertEqual(exit_code, 0, report)
            self.assertTrue(report["payload_ready"], report["missing"])
            self.assertEqual(report["missing"], [])

            provenance.refresh_staged_hashes(dest)
            sums_after = (dest / "provenance" / "SHA256SUMS.txt").read_text(encoding="utf-8")
            self.assertEqual(sums_after, sums_before)


if __name__ == "__main__":
    unittest.main()

"""Structural regression checks for the fail-closed macOS release scripts."""

from pathlib import Path
import hashlib
import json
import os
import plistlib
import re
import shutil
import stat
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
PACKAGE = ROOT / "scripts" / "package-macos.sh"
NOTARIZE = ROOT / "scripts" / "notarize-macos-beta.sh"


class MacosReleaseScriptTests(unittest.TestCase):
    def test_shell_syntax(self):
        for script in (PACKAGE, NOTARIZE):
            with self.subTest(script=script.name):
                subprocess.run(["bash", "-n", str(script)], check=True)

    def test_package_defaults_to_arm64_app_and_guards_complete_release_set(self):
        text = PACKAGE.read_text(encoding="utf-8")
        self.assertIn("git status --porcelain=v1 --untracked-files=all", text)
        self.assertIn("[release|debug] [--beta-release]", text)
        self.assertIn('beta_release=0', text)
        self.assertIn('if [ "$beta_release" -eq 0 ]; then', text)
        self.assertIn('lipo -archs "$app_binary"', text)
        self.assertIn('if [ "$app_archs" != "arm64" ]; then', text)
        self.assertIn("App-only build complete", text)
        self.assertIn("release --beta-release", text)
        self.assertEqual(text.count("--local-payload-only"), 2)
        self.assertIn("hdiutil is required for the macOS release DMG", text)
        self.assertIn('"$(basename "$source_archive_path")"', text)
        nested_sign = text.index('codesign --force --sign - "$dylib"')
        refresh = text.index("--refresh-staged-hashes")
        xattr_scrub = text.rindex('xattr -cr "$app_dir"')
        chmod_norm = text.rindex('chmod -R u+rwX,go+rX "$app_dir"')
        outer_sign = text.index('codesign --force --sign - "$app_dir"')
        perm_audit = text.index(
            'find "$app_dir" \\( -type d ! -perm -0555 -o -type f ! -perm -0444 \\)'
        )
        app_only_exit = text.index('if [ "$beta_release" -eq 0 ]; then')
        archive = text.index('ditto -c -k --norsrc --keepParent "$app_dir"')
        dmg_sign = text.index('codesign --force --sign - "$dmg_path"')
        dmg_verify = text.index('codesign --verify --verbose=2 "$dmg_path"')
        sums = text.index("shasum -a 256")
        self.assertLess(nested_sign, refresh)
        self.assertLess(refresh, xattr_scrub)
        self.assertLess(xattr_scrub, outer_sign)
        self.assertLess(chmod_norm, outer_sign)
        self.assertLess(outer_sign, perm_audit)
        self.assertLess(perm_audit, app_only_exit)
        self.assertLess(app_only_exit, archive)
        self.assertLess(perm_audit, archive)
        self.assertLess(archive, dmg_sign)
        self.assertLess(dmg_sign, dmg_verify)
        self.assertLess(dmg_verify, sums)
        self.assertNotIn("--sequesterRsrc", text)
        self.assertNotIn('codesign --force --deep --sign - "$app_dir"', text)
        self.assertNotIn('rm -rf "$project_root/dist"', text)
        self.assertNotIn("portable-media-corresponding-source.tar.xz\"\nrm", text)
        self.assertGreater(text.index("media-provenance-final.json"), outer_sign)
        self.assertNotIn(
            'hdiutil convert "$dmg_rw" -format UDZO -ov -o "$dmg_path" >/dev/null 2>&1 ||',
            text,
        )

    def test_notarization_requires_explicit_beta_release_package(self):
        text = NOTARIZE.read_text(encoding="utf-8")
        self.assertIn("package-macos.sh release --beta-release first", text)

    def test_package_editor_binary_and_plist_use_the_same_git_metadata(self):
        text = PACKAGE.read_text(encoding="utf-8")
        commit = text.index('commit="$(git rev-parse --verify HEAD)"')
        build = text.index('build_number="$(git rev-list --count HEAD)"')
        export = text.index(
            'export NEOFLASH_GIT_COMMIT="$commit" NEOFLASH_BUILD_NUMBER="$build_number"'
        )
        self.assertLess(max(commit, build), export)
        self.assertLess(export, text.index("cargo build --locked --release -p neoflash-editor"))
        self.assertLess(export, text.index("cargo build --locked -p neoflash-editor"))
        self.assertIn('<key>NeoFlashGitCommit</key><string>$commit</string>', text)
        self.assertIn('<key>CFBundleVersion</key><string>$build_number</string>', text)

    def test_package_info_plist_declares_exported_nflash_uti_and_document_types(self):
        text = PACKAGE.read_text(encoding="utf-8")
        match = re.search(
            r'cat > "\$app_dir/Contents/Info\.plist" <<PLIST\n(.*?)\nPLIST',
            text,
            re.DOTALL,
        )
        self.assertIsNotNone(match)
        rendered = (
            match.group(1)
            .replace(
                "$icon_plist_keys",
                "<key>CFBundleIconFile</key><string>NeoFlash</string>",
            )
            .replace("$version", "0.1.0-beta.3")
            .replace("$build_number", "100")
            .replace("$commit", "deadbeef")
            .replace("$profile", "release")
        )
        plist = plistlib.loads(rendered.encode("utf-8"))
        with tempfile.NamedTemporaryFile("wb", suffix=".plist") as handle:
            handle.write(rendered.encode("utf-8"))
            handle.flush()
            subprocess.run(["plutil", "-lint", handle.name], check=True)

        utis = plist["UTExportedTypeDeclarations"]
        self.assertEqual(len(utis), 1)
        self.assertEqual(utis[0]["UTTypeIdentifier"], "app.neoflash.project")
        self.assertEqual(
            utis[0]["UTTypeConformsTo"],
            ["public.data", "public.composite-content"],
        )
        self.assertEqual(
            utis[0]["UTTypeTagSpecification"]["public.filename-extension"],
            ["nflash"],
        )
        self.assertEqual(
            utis[0]["UTTypeTagSpecification"]["public.mime-type"],
            ["application/vnd.neoflash.project+json"],
        )

        imported_utis = plist["UTImportedTypeDeclarations"]
        self.assertEqual(len(imported_utis), 1)
        self.assertEqual(
            imported_utis[0]["UTTypeIdentifier"], "com.adobe.actionscript-source"
        )
        self.assertEqual(
            imported_utis[0]["UTTypeConformsTo"],
            ["public.source-code", "public.plain-text"],
        )
        self.assertEqual(
            imported_utis[0]["UTTypeTagSpecification"]["public.filename-extension"],
            ["as"],
        )
        self.assertEqual(
            imported_utis[0]["UTTypeTagSpecification"]["public.mime-type"],
            ["text/x-actionscript", "application/x-actionscript"],
        )

        doc_types = {entry["CFBundleTypeName"]: entry for entry in plist["CFBundleDocumentTypes"]}
        for name, entry in doc_types.items():
            with self.subTest(doc_type=name):
                if name != "Flash Authoring Document":
                    self.assertTrue(entry.get("LSItemContentTypes"))
                self.assertTrue(entry.get("CFBundleTypeExtensions"))

        owner = doc_types["NeoFlash Document"]
        self.assertEqual(owner["CFBundleTypeRole"], "Editor")
        self.assertEqual(owner["LSHandlerRank"], "Owner")
        self.assertEqual(owner["LSItemContentTypes"], ["app.neoflash.project"])
        self.assertEqual(owner["CFBundleTypeExtensions"], ["nflash"])
        self.assertEqual(owner["CFBundleTypeIconFile"], "AppIcon")

        as_source = doc_types["ActionScript Source"]
        self.assertEqual(as_source["CFBundleTypeRole"], "Editor")
        self.assertEqual(as_source["LSHandlerRank"], "Alternate")
        self.assertEqual(as_source["CFBundleTypeExtensions"], ["as"])
        self.assertEqual(
            as_source["LSItemContentTypes"],
            [
                "com.adobe.actionscript-source",
                "com.apple.applesingle-archive",
                "public.source-code",
                "public.script",
                "public.plain-text",
            ],
        )

        fla = doc_types["Flash Authoring Document"]
        self.assertEqual(fla["CFBundleTypeRole"], "Editor")
        self.assertEqual(fla["LSHandlerRank"], "Alternate")
        self.assertEqual(fla["CFBundleTypeExtensions"], ["fla"])
        self.assertEqual(fla["CFBundleTypeOSTypes"], ["SPA "])
        self.assertNotIn("LSItemContentTypes", fla)

        viewer = doc_types["Flash & Design Interchange Documents"]
        self.assertEqual(viewer["CFBundleTypeRole"], "Viewer")
        self.assertEqual(viewer["LSHandlerRank"], "Alternate")
        self.assertEqual(
            viewer["LSItemContentTypes"],
            [
                "com.apple.applesingle-archive",
                "com.adobe.actionscript-source",
                "public.source-code",
                "public.script",
                "public.plain-text",
                "public.data",
                "public.content",
                "public.item",
                "public.folder",
                "public.archive",
                "com.adobe.pdf",
                "com.adobe.illustrator.ai-image",
                "com.adobe.encapsulated-postscript",
                "com.adobe.photoshop-image",
                "public.svg-image",
            ],
        )
        self.assertEqual(
            viewer["CFBundleTypeExtensions"],
            [
                "xfl",
                "as",
                "swf",
                "swc",
                "fig",
                "figma",
                "svg",
                "psd",
                "psb",
                "pdf",
                "ai",
                "eps",
                "fxg",
            ],
        )

    def test_notarization_is_staged_and_preserves_source_and_dmg_wrapper(self):
        text = NOTARIZE.read_text(encoding="utf-8")
        self.assertIn('staged_app="$work_root/NeoFlash.app"', text)
        self.assertIn("media-provenance-before-signing.json", text)
        self.assertIn("--refresh-staged-hashes", text)
        self.assertIn("media-provenance-final.json", text)
        self.assertIn('"$(basename "$staged_source")"', text)
        self.assertIn('ln -s /Applications "$dmg_stage/Applications"', text)
        self.assertIn("Licenses and source.txt", text)
        self.assertIn("commit_started=1", text)
        self.assertIn("commit_complete=1", text)
        self.assertIn(
            'restore_backup_path "$backup_dir/NeoFlash.app" "$app_dir" tree',
            text,
        )
        self.assertIn('/bin/mv "$backup_path" "$live_path"', text)
        outer_sign = text.index('  "$staged_app"\ncodesign --verify')
        self.assertGreater(text.index("media-provenance-final.json"), outer_sign)

    @staticmethod
    def _snapshot_dir(root: Path) -> dict[str, dict[str, object]]:
        records: dict[str, dict[str, object]] = {}

        def walk(cur: Path) -> None:
            rel = "." if cur == root else cur.relative_to(root).as_posix()
            st = cur.lstat()
            if stat.S_ISLNK(st.st_mode):
                records[rel] = {"kind": "symlink", "target": os.readlink(cur)}
                return
            if stat.S_ISDIR(st.st_mode):
                records[rel] = {"kind": "dir", "mode": stat.S_IMODE(st.st_mode)}
                for child in sorted(cur.iterdir(), key=lambda p: p.name):
                    walk(child)
                return
            digest = hashlib.sha256(cur.read_bytes()).hexdigest()
            records[rel] = {
                "kind": "file",
                "mode": stat.S_IMODE(st.st_mode),
                "size": st.st_size,
                "sha256": digest,
            }

        if root.exists():
            walk(root)
        return records

    def _create_isolated_package_macos_fixture(self, base: Path) -> tuple[Path, Path]:
        repo = base / "repo"
        (repo / "scripts").mkdir(parents=True)
        (repo / "crates/neoflash-editor/assets/app-icon").mkdir(parents=True)
        (repo / ".gitignore").write_text("/dist/\n/target/\n", encoding="utf-8")
        (repo / "THIRD_PARTY_NOTICES.txt").write_text("notices\n", encoding="utf-8")
        (repo / "LICENSE-MIT").write_text("MIT\n", encoding="utf-8")
        (repo / "LICENSE-APACHE").write_text("Apache\n", encoding="utf-8")
        (repo / "crates/neoflash-editor/assets/app-icon/NeoFlash.icns").write_bytes(b"ICNS-STUB")

        pkg_script = repo / "scripts/package-macos.sh"
        shutil.copy2(PACKAGE, pkg_script)
        pkg_script.chmod(0o755)

        build_web = repo / "scripts/build-web.sh"
        build_web.write_text(
            "#!/usr/bin/env bash\n"
            "set -euo pipefail\n"
            'if [ "${MOCK_FAIL_STAGE:-}" = "build-web" ]; then exit 41; fi\n'
            'mkdir -p "${CARGO_TARGET_DIR:-target}/web-runtime"\n'
            'printf "// web js\\n" > "${CARGO_TARGET_DIR:-target}/web-runtime/neoflash_web.js"\n'
            'printf "\\0asm" > "${CARGO_TARGET_DIR:-target}/web-runtime/neoflash_web_bg.wasm"\n',
            encoding="utf-8",
        )
        build_web.chmod(0o755)

        stage_media = repo / "scripts/stage-bundled-media.py"
        stage_media.write_text(
            "import sys\n"
            "from pathlib import Path\n"
            'dest = Path(sys.argv[sys.argv.index("--dest") + 1])\n'
            '(dest / "bin").mkdir(parents=True, exist_ok=True)\n'
            '(dest / "lib").mkdir(parents=True, exist_ok=True)\n'
            '(dest / "bin/ffmpeg").write_bytes(b"ffmpeg-stub")\n'
            '(dest / "bin/ffmpeg").chmod(0o755)\n'
            '(dest / "lib/libavcodec.dylib").write_bytes(b"dylib-stub")\n'
            '(dest / "lib/libavcodec.dylib").chmod(0o755)\n',
            encoding="utf-8",
        )

        stage_rust = repo / "scripts/stage-rust-dependency-licenses.py"
        stage_rust.write_text(
            "import os, sys\n"
            "from pathlib import Path\n"
            'if os.environ.get("MOCK_FAIL_STAGE") == "rust-licenses": raise SystemExit(42)\n'
            'dest = Path(sys.argv[sys.argv.index("--dest") + 1])\n'
            "dest.mkdir(parents=True, exist_ok=True)\n"
            '(dest / "rust-dependency-licenses.json").write_text("{}", encoding="utf-8")\n',
            encoding="utf-8",
        )

        media_prov = repo / "scripts/bundled-media-provenance.py"
        media_prov.write_text(
            "import os, sys\n"
            "from pathlib import Path\n"
            'stage = "provenance-refresh" if "--refresh-staged-hashes" in sys.argv else "provenance-final"\n'
            'if os.environ.get("MOCK_FAIL_STAGE") == stage: raise SystemExit(43)\n'
            'if "--archive" in sys.argv:\n'
            '    arc = Path(sys.argv[sys.argv.index("--archive") + 1])\n'
            "    arc.parent.mkdir(parents=True, exist_ok=True)\n"
            '    arc.write_bytes(b"NEW-MEDIA-CORRESPONDING-SOURCE-XZ")\n'
            'rep = Path(sys.argv[sys.argv.index("--report") + 1])\n'
            "rep.parent.mkdir(parents=True, exist_ok=True)\n"
            'rep.write_text("{\\"ok\\":true}\\n", encoding="utf-8")\n',
            encoding="utf-8",
        )

        subprocess.run(["git", "init", "--quiet", str(repo)], check=True)
        subprocess.run(["git", "-C", str(repo), "config", "user.email", "test@neoflash.invalid"], check=True)
        subprocess.run(["git", "-C", str(repo), "config", "user.name", "NeoFlash Test"], check=True)
        subprocess.run(["git", "-C", str(repo), "add", "."], check=True)
        subprocess.run(["git", "-C", str(repo), "commit", "--quiet", "-m", "init fixture"], check=True)

        # Populate fake HOME/.cargo/bin tool stubs (prepended first in package-macos.sh PATH).
        fake_home = base / "home"
        bin_dir = fake_home / ".cargo/bin"
        bin_dir.mkdir(parents=True)

        def write_tool(name: str, body: str) -> Path:
            p = bin_dir / name
            p.write_text(body, encoding="utf-8")
            p.chmod(0o755)
            return p

        write_tool(
            "cargo",
            "#!/usr/bin/env bash\n"
            "set -euo pipefail\n"
            'if [ "${MOCK_FAIL_STAGE:-}" = "cargo" ]; then exit 44; fi\n'
            'profile="debug"\n'
            'target_dir=""\n'
            'while [ "$#" -gt 0 ]; do\n'
            '  case "$1" in\n'
            '    --release) profile="release"; shift ;;\n'
            '    --target-dir) target_dir="$2"; shift 2 ;;\n'
            '    *) shift ;;\n'
            '  esac\n'
            'done\n'
            'if [ -n "${MOCK_RECORD_ENV_FILE:-}" ]; then\n'
            '  python3 -c "import json, os, sys; open(sys.argv[1], \'w\').write(json.dumps({\'NEOFLASH_GIT_COMMIT\': os.environ.get(\'NEOFLASH_GIT_COMMIT\'), \'NEOFLASH_BUILD_NUMBER\': os.environ.get(\'NEOFLASH_BUILD_NUMBER\'), \'CARGO_TARGET_DIR\': os.environ.get(\'CARGO_TARGET_DIR\'), \'arg_target_dir\': sys.argv[2]}))" "$MOCK_RECORD_ENV_FILE" "$target_dir"\n'
            'fi\n'
            'out_dir="${target_dir:-${CARGO_TARGET_DIR:-target}}/$profile"\n'
            'mkdir -p "$out_dir"\n'
            'emit_ver="${MOCK_BINARY_VERSION:-0.1.0-beta.3}"\n'
            'emit_commit="${MOCK_BINARY_COMMIT:-$NEOFLASH_GIT_COMMIT}"\n'
            'emit_build="${MOCK_BINARY_BUILD:-$NEOFLASH_BUILD_NUMBER}"\n'
            'cat > "$out_dir/neoflash-editor" <<EOF\n'
            '#!/bin/sh\n'
            'if [ "\\${1:-}" = "--headless" ] && [ "\\${2:-}" = "version" ]; then\n'
            '  printf \'{"ok":true,"command":"version","version":"%s","commit":"%s","build_number":%s}\\n\' "$emit_ver" "$emit_commit" "$emit_build"\n'
            '  exit 0\n'
            'fi\n'
            'exit 0\n'
            'EOF\n'
            'chmod 0755 "$out_dir/neoflash-editor"\n',
        )
        write_tool(
            "lipo",
            "#!/bin/sh\n"
            'printf "%s\\n" "${MOCK_LIPO_ARCH:-arm64}"\n',
        )
        write_tool(
            "xcrun",
            "#!/bin/sh\n"
            # Return non-zero on `xcrun --find actool` so fixture uses NeoFlash.icns directly.
            "exit 1\n",
        )
        write_tool(
            "codesign",
            "#!/bin/sh\n"
            'if [ "${MOCK_FAIL_STAGE:-}" = "codesign-verify-dmg" ] && [ "${1:-}" = "--verify" ]; then\n'
            '  case "$*" in *.dmg*) exit 45 ;; esac\n'
            'fi\n'
            'if [ "${MOCK_FAIL_STAGE:-}" = "codesign-app" ] && [ "${1:-}" = "--verify" ]; then exit 46; fi\n'
            "exit 0\n",
        )
        write_tool(
            "hdiutil",
            "#!/usr/bin/env bash\n"
            "set -euo pipefail\n"
            'verb="$1"\n'
            'case "$verb" in\n'
            '  create)\n'
            '    if [ "${MOCK_FAIL_STAGE:-}" = "hdiutil-create" ]; then exit 47; fi\n'
            '    out="${@: -1}"\n'
            '    printf "UDRW-MOCK" > "$out"\n'
            '    ;;\n'
            '  attach|detach)\n'
            '    exit 0\n'
            '    ;;\n'
            '  convert)\n'
            '    if [ "${MOCK_FAIL_STAGE:-}" = "hdiutil-convert" ]; then exit 48; fi\n'
            '    out="${@: -1}"\n'
            '    printf "UDZO-MOCK-NEW-DMG" > "$out"\n'
            '    ;;\n'
            'esac\n',
        )
        write_tool("SetFile", "#!/bin/sh\nexit 0\n")

        # Populate pre-existing 5 macOS deliverables + Windows/portable siblings in dist/.
        dist = repo / "dist"
        old_app = dist / "NeoFlash.app/Contents/MacOS"
        old_app.mkdir(parents=True)
        (old_app / "neoflash-editor").write_bytes(b"OLD-VALID-MACOS-APP-BINARY")
        (old_app / "neoflash-editor").chmod(0o755)
        (dist / "NeoFlash.app/Contents/Info.plist").write_bytes(b"OLD-VALID-INFO-PLIST")
        (dist / "NeoFlash-0.1.0-beta.3-macos-arm64.zip").write_bytes(b"OLD-VALID-MACOS-ZIP")
        (dist / "NeoFlash-0.1.0-beta.3-macos-arm64.dmg").write_bytes(b"OLD-VALID-MACOS-DMG")
        (dist / "NeoFlash-0.1.0-beta.3-media-corresponding-source.tar.xz").write_bytes(
            b"OLD-VALID-MACOS-SOURCE"
        )
        (dist / "NeoFlash-0.1.0-beta.3-SHA256SUMS.txt").write_bytes(b"OLD-VALID-MACOS-SUMS\n")
        (dist / "NeoFlash-0.1.0-beta.3-windows-x64-preview.zip").write_bytes(b"WIN-PREVIEW-ZIP")
        (dist / "NeoFlash-0.1.0-beta.3-portable-media-corresponding-source.tar.xz").write_bytes(
            b"PORTABLE-MEDIA-SRC"
        )

        return repo, fake_home

    def test_b01_failed_app_only_and_beta_release_preserve_existing_dist_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            repo, fake_home = self._create_isolated_package_macos_fixture(base)
            dist = repo / "dist"
            before = self._snapshot_dir(dist)

            fail_mv = base / "fail-mv.sh"
            fail_mv.write_text(
                "#!/usr/bin/env bash\n"
                'dst="${@: -1}"\n'
                'case "$dst" in\n'
                '  */incoming/*|*/backup/*) exec /bin/mv "$@" ;;\n'
                '  *) exit 55 ;;\n'
                'esac\n',
                encoding="utf-8",
            )
            fail_mv.chmod(0o755)

            scenarios = [
                ("app-only-build-web", [], {"MOCK_FAIL_STAGE": "build-web"}),
                ("app-only-cargo", [], {"MOCK_FAIL_STAGE": "cargo"}),
                ("app-only-wrong-arch", [], {"MOCK_LIPO_ARCH": "x86_64"}),
                ("app-only-codesign", [], {"MOCK_FAIL_STAGE": "codesign-app"}),
                ("app-only-swap-rollback", [], {"NEOFLASH_PACKAGE_MV_BIN": str(fail_mv)}),
                ("beta-build-web", ["release", "--beta-release"], {"MOCK_FAIL_STAGE": "build-web"}),
                (
                    "beta-provenance",
                    ["release", "--beta-release"],
                    {"MOCK_FAIL_STAGE": "provenance-refresh"},
                ),
                (
                    "beta-hdiutil-convert",
                    ["release", "--beta-release"],
                    {"MOCK_FAIL_STAGE": "hdiutil-convert"},
                ),
                (
                    "beta-dmg-verify",
                    ["release", "--beta-release"],
                    {"MOCK_FAIL_STAGE": "codesign-verify-dmg"},
                ),
                (
                    "beta-swap-rollback",
                    ["release", "--beta-release"],
                    {"NEOFLASH_PACKAGE_MV_BIN": str(fail_mv)},
                ),
            ]
            for label, args, extra_env in scenarios:
                with self.subTest(scenario=label):
                    env = os.environ.copy()
                    env["HOME"] = str(fake_home)
                    env.update(extra_env)
                    res = subprocess.run(
                        ["bash", str(repo / "scripts/package-macos.sh"), *args],
                        cwd=repo,
                        env=env,
                        capture_output=True,
                        text=True,
                    )
                    self.assertNotEqual(res.returncode, 0, f"{label} unexpectedly succeeded")
                    self.assertEqual(
                        self._snapshot_dir(dist),
                        before,
                        f"dist/ changed after {label}: stderr={res.stderr}",
                    )
                    if (repo / "target/package-macos").exists():
                        self.assertEqual(list((repo / "target/package-macos").iterdir()), [])

            # Verify --beta-release success atomically updates the 5 macOS deliverables while keeping Windows/portable siblings.
            ok_env = os.environ.copy()
            ok_env["HOME"] = str(fake_home)
            ok_res = subprocess.run(
                ["bash", str(repo / "scripts/package-macos.sh"), "release", "--beta-release"],
                cwd=repo,
                env=ok_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(ok_res.returncode, 0, ok_res.stderr)
            self.assertEqual(
                (dist / "NeoFlash-0.1.0-beta.3-macos-arm64.dmg").read_bytes(),
                b"UDZO-MOCK-NEW-DMG",
            )
            self.assertEqual(
                (dist / "NeoFlash-0.1.0-beta.3-windows-x64-preview.zip").read_bytes(),
                b"WIN-PREVIEW-ZIP",
            )
            self.assertEqual(
                (dist / "NeoFlash-0.1.0-beta.3-portable-media-corresponding-source.tar.xz").read_bytes(),
                b"PORTABLE-MEDIA-SRC",
            )

    def test_b02_package_macos_pins_target_dir_and_rejects_mismatched_binary_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            repo, fake_home = self._create_isolated_package_macos_fixture(base)
            dist = repo / "dist"
            before = self._snapshot_dir(dist)
            head_commit = subprocess.check_output(
                ["git", "-C", str(repo), "rev-parse", "--verify", "HEAD"], text=True
            ).strip()
            head_build = subprocess.check_output(
                ["git", "-C", str(repo), "rev-list", "--count", "HEAD"], text=True
            ).strip()

            custom_target = base / "external-cargo-target"
            (custom_target / "release").mkdir(parents=True)
            stale_bin = custom_target / "release/neoflash-editor"
            stale_bin.write_text("#!/bin/sh\nexit 99\n", encoding="utf-8")
            stale_bin.chmod(0o755)
            recorded_env = base / "recorded-cargo-env.json"

            # 1. Contradictory inherited NEOFLASH_GIT_COMMIT / NEOFLASH_BUILD_NUMBER and custom CARGO_TARGET_DIR
            #    are overridden before cargo runs.
            env = os.environ.copy()
            env.update(
                {
                    "HOME": str(fake_home),
                    "NEOFLASH_GIT_COMMIT": "f" * 40,
                    "NEOFLASH_BUILD_NUMBER": "99999",
                    "CARGO_TARGET_DIR": str(custom_target),
                    "MOCK_RECORD_ENV_FILE": str(recorded_env),
                }
            )
            ok = subprocess.run(
                ["bash", str(repo / "scripts/package-macos.sh")],
                cwd=repo,
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(ok.returncode, 0, ok.stderr)
            recorded = json.loads(recorded_env.read_text(encoding="utf-8"))
            self.assertEqual(recorded["NEOFLASH_GIT_COMMIT"], head_commit)
            self.assertEqual(recorded["NEOFLASH_BUILD_NUMBER"], head_build)
            self.assertEqual(Path(recorded["CARGO_TARGET_DIR"]).resolve(), (repo / "target").resolve())
            self.assertEqual(Path(recorded["arg_target_dir"]).resolve(), (repo / "target").resolve())

            # 2. If the compiled binary's embedded identity disagrees with HEAD, packaging fails closed
            #    without clobbering existing dist/ deliverables.
            after_first_ok = self._snapshot_dir(dist)
            bad_env = env.copy()
            bad_env["MOCK_BINARY_COMMIT"] = "0" * 40
            bad_res = subprocess.run(
                ["bash", str(repo / "scripts/package-macos.sh")],
                cwd=repo,
                env=bad_env,
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(bad_res.returncode, 0)
            self.assertIn("embedded identity", bad_res.stderr)
            self.assertEqual(self._snapshot_dir(dist), after_first_ok)
            self.assertNotEqual(after_first_ok, before)


if __name__ == "__main__":
    unittest.main()

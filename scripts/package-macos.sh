#!/usr/bin/env bash
set -euo pipefail
default_project_root="$(cd "$(dirname "$0")/.." && pwd)"
project_root="${NEOFLASH_PACKAGE_PROJECT_ROOT:-$default_project_root}"
cd "$project_root"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
mv_bin="${NEOFLASH_PACKAGE_MV_BIN:-/bin/mv}"
forward_swap_mv() { command "$mv_bin" "$@"; }

usage() {
  printf '%s\n' 'Usage: scripts/package-macos.sh [release|debug] [--beta-release]'
  printf '%s\n' '  default: build only dist/NeoFlash.app for Apple Silicon'
  printf '%s\n' '  --beta-release: also build ZIP, DMG, corresponding source and SHA256SUMS'
}

profile="release"
profile_seen=0
beta_release=0
for arg in "$@"; do
  case "$arg" in
    release|debug)
      if [ "$profile_seen" -eq 1 ]; then
        usage >&2
        exit 1
      fi
      profile="$arg"
      profile_seen=1
      ;;
    --beta-release)
      beta_release=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      usage >&2
      exit 1
      ;;
  esac
done
if [ "$beta_release" -eq 1 ] && [ "$profile" != "release" ]; then
  printf '%s\n' 'A full Beta release must use the release Cargo profile.' >&2
  exit 1
fi

if [ -n "$(git status --porcelain=v1 --untracked-files=all)" ]; then
  printf '%s\n' 'Refusing to package source files that do not exactly match HEAD.' >&2
  exit 1
fi
if [ "$(git rev-parse --is-shallow-repository)" = "true" ]; then
  printf '%s\n' 'Refusing to package a shallow checkout: the real build number is unavailable.' >&2
  exit 1
fi
version="0.1.0-beta.2"
commit="$(git rev-parse --verify HEAD)"
build_number="$(git rev-list --count HEAD)"
dist_dir="${NEOFLASH_DIST_DIR:-$project_root/dist}"
source_archive_name="NeoFlash-${version}-media-corresponding-source.tar.xz"
final_zip_path="$dist_dir/NeoFlash-${version}-macos-arm64.zip"
final_dmg_path="$dist_dir/NeoFlash-${version}-macos-arm64.dmg"
final_source_archive_path="$dist_dir/$source_archive_name"
final_sums_path="$dist_dir/NeoFlash-${version}-SHA256SUMS.txt"
final_app_dir="$dist_dir/NeoFlash.app"
final_studio_app_dir="$dist_dir/NeoFlash UI Studio.app"

work_parent="${NEOFLASH_PACKAGE_WORK_PARENT:-$project_root/target/package-macos}"
mkdir -p "$work_parent"
work_root="$(mktemp -d "$work_parent/run.XXXXXX")"
zip_path="$work_root/NeoFlash-${version}-macos-arm64.zip"
dmg_path="$work_root/NeoFlash-${version}-macos-arm64.dmg"
source_archive_path="$work_root/$source_archive_name"
sums_path="$work_root/NeoFlash-${version}-SHA256SUMS.txt"
app_dir="$work_root/NeoFlash.app"
studio_app_dir="$work_root/NeoFlash UI Studio.app"
source_bundle_dir="$work_root/media-corresponding-source"
source_archive_stage="$work_root/stage-$source_archive_name"
source_report="$work_root/media-provenance-report.json"
dmg_stage="$work_root/dmg-stage"
dmg_rw="$work_root/dmg-stage.rw.dmg"
dmg_mount=""
dmg_attached=0
tx_dir=""
backup_dir=""
commit_started=0
commit_complete=0
package_complete=0
cleanup_ran=0

restore_backup_entry() {
  local backup_entry="$1"
  local live_entry="$2"
  local kind="$3"
  if [ ! -e "$backup_entry" ] && [ ! -L "$backup_entry" ]; then
    return 0
  fi
  if [ "$kind" = "tree" ]; then
    /bin/rm -rf "$live_entry" || return 1
  else
    /bin/rm -f "$live_entry" || return 1
  fi
  if [ -e "$live_entry" ] || [ -L "$live_entry" ]; then
    return 1
  fi
  /bin/mv "$backup_entry" "$live_entry" || return 1
  if [ ! -e "$live_entry" ] && [ ! -L "$live_entry" ]; then
    return 1
  fi
  if [ -e "$backup_entry" ] || [ -L "$backup_entry" ]; then
    return 1
  fi
}

cleanup_incomplete_package() {
  if [ "${cleanup_ran:-0}" -eq 1 ]; then
    return 0
  fi
  cleanup_ran=1
  set +e
  if [ -n "$dmg_mount" ]; then
    if [ "$dmg_attached" -eq 1 ] || mount | grep -Fq " on $dmg_mount "; then
      hdiutil detach "$dmg_mount" >/dev/null 2>&1 \
        || hdiutil detach -force "$dmg_mount" >/dev/null 2>&1 \
        || true
      dmg_attached=0
    fi
    rmdir "$dmg_mount" 2>/dev/null || true
    dmg_mount=""
  fi
  local rollback_failed=0
  if [ "$commit_started" -eq 1 ] && [ "$commit_complete" -eq 0 ]; then
    restore_backup_entry "$backup_dir/NeoFlash.app" "$final_app_dir" tree || rollback_failed=1
    restore_backup_entry "$backup_dir/NeoFlash UI Studio.app" "$final_studio_app_dir" tree || rollback_failed=1
    restore_backup_entry "$backup_dir/$(basename "$final_zip_path")" "$final_zip_path" file || rollback_failed=1
    restore_backup_entry "$backup_dir/$(basename "$final_dmg_path")" "$final_dmg_path" file || rollback_failed=1
    restore_backup_entry "$backup_dir/$source_archive_name" "$final_source_archive_path" file || rollback_failed=1
    restore_backup_entry "$backup_dir/$(basename "$final_sums_path")" "$final_sums_path" file || rollback_failed=1
  fi
  if [ "$rollback_failed" -eq 0 ] && [ -n "$tx_dir" ] && [ -d "$tx_dir" ]; then
    /bin/rm -rf "$tx_dir" || rollback_failed=1
  fi
  if [ "$rollback_failed" -ne 0 ]; then
    printf 'CRITICAL: rollback could not restore all release files; backup preserved at %s\n' "$tx_dir" >&2
  fi
  if [ -n "$work_root" ] && [ -d "$work_root" ]; then
    /bin/rm -rf "$work_root"
  fi
}

handle_signal() {
  local exit_code="$1"
  trap - EXIT HUP INT TERM
  cleanup_incomplete_package
  exit "$exit_code"
}

trap cleanup_incomplete_package EXIT
trap 'handle_signal 129' HUP
trap 'handle_signal 130' INT
trap 'handle_signal 143' TERM

# Stage all outputs inside private $work_root first so pre-existing deliverables in dist/
# (including Windows/Linux previews and *-portable-media-corresponding-source.tar.xz)
# remain untouched if any build, signing, provenance, DMG, or checksum gate fails.
export CARGO_TARGET_DIR="$project_root/target"
./scripts/build-web.sh
# Embed the same revision and build number that go into Info.plist, even if the caller
# supplied build metadata from another checkout.
export NEOFLASH_GIT_COMMIT="$commit" NEOFLASH_BUILD_NUMBER="$build_number"
case "$profile" in
  release) cargo build --locked --release -p neoflash-editor --target-dir "$project_root/target" ;;
  debug) cargo build --locked -p neoflash-editor --target-dir "$project_root/target" ;;
esac
app_binary="$project_root/target/$profile/neoflash-editor"
app_archs="$(lipo -archs "$app_binary")"
if [ "$app_archs" != "arm64" ]; then
  printf 'Refusing to package a non-Apple-Silicon binary: %s (%s)\n' "$app_binary" "$app_archs" >&2
  exit 1
fi
# Verify that the compiled executable actually embeds the exact Git commit, build number,
# and version before assembling the app bundle (isolated from any sibling Info.plist/JSON).
identity_probe_dir="$work_root/identity-probe/isolated"
mkdir -p "$identity_probe_dir"
cp "$app_binary" "$identity_probe_dir/neoflash-editor"
chmod 0755 "$identity_probe_dir/neoflash-editor"
identity_json="$("$identity_probe_dir/neoflash-editor" --headless version)"
rm -rf "$work_root/identity-probe"
python3 - "$identity_json" "$version" "$commit" "$build_number" <<'PY'
import json
import sys

raw_json, exp_ver, exp_commit, exp_build = sys.argv[1:]
data = json.loads(raw_json)
if (
    data.get("ok") is not True
    or data.get("version") != exp_ver
    or data.get("commit") != exp_commit
    or data.get("build_number") != int(exp_build)
):
    sys.stderr.write(
        f"Refusing to package binary whose embedded identity {data!r} does not match "
        f"version={exp_ver!r}, commit={exp_commit!r}, build_number={int(exp_build)!r}.\n"
    )
    sys.exit(1)
PY
# App icon (crates/neoflash-editor/assets/app-icon, regenerate with scripts/build-app-icon.py): NeoFlash.icns
# carries every size for macOS 15; with Xcode's actool the Icon Composer document is compiled into Assets.car so
# macOS 26+ shows its light, dark and tinted appearances.
icon_src="$project_root/crates/neoflash-editor/assets/app-icon"
icon_car_dir="$project_root/target/app-icon/actool"
icon_plist_keys='<key>CFBundleIconFile</key><string>NeoFlash</string>'
rm -rf "$icon_car_dir"
if xcrun --find actool >/dev/null 2>&1; then
  mkdir -p "$icon_car_dir"
  if xcrun actool "$icon_src/NeoFlash.icon" --compile "$icon_car_dir" --app-icon NeoFlash --platform macosx \
      --minimum-deployment-target 15.0 --output-partial-info-plist "$icon_car_dir/partial.plist" >/dev/null 2>&1 \
      && [ -f "$icon_car_dir/Assets.car" ]; then
    icon_plist_keys="$icon_plist_keys<key>CFBundleIconName</key><string>NeoFlash</string>"
  else
    printf '%s\n' 'warning: actool could not compile NeoFlash.icon; packaging NeoFlash.icns only.' >&2
    rm -rf "$icon_car_dir"
  fi
fi
install_app_icon() {
  cp "$icon_src/NeoFlash.icns" "$1/NeoFlash.icns"
  cp "$icon_src/NeoFlash.icns" "$1/AppIcon.icns"
  if [ -f "$icon_car_dir/Assets.car" ]; then
    cp "$icon_car_dir/Assets.car" "$1/Assets.car"
  fi
}

rm -rf "$app_dir"
mkdir -p \
  "$app_dir/Contents/MacOS" \
  "$app_dir/Contents/Resources/runtime" \
  "$app_dir/Contents/Resources/licenses/neoflash"
cp "$app_binary" "$app_dir/Contents/MacOS/neoflash-editor"
cp "$project_root/target/web-runtime/neoflash_web.js" "$project_root/target/web-runtime/neoflash_web_bg.wasm" "$app_dir/Contents/Resources/runtime/"
if [ -f "$project_root/target/web-runtime/as-intrinsics.js" ]; then
  cp "$project_root/target/web-runtime/as-intrinsics.js" "$app_dir/Contents/Resources/runtime/"
fi
cp THIRD_PARTY_NOTICES.txt "$app_dir/Contents/Resources/THIRD_PARTY_NOTICES.txt"
cp LICENSE-MIT LICENSE-APACHE "$app_dir/Contents/Resources/licenses/neoflash/"
install_app_icon "$app_dir/Contents/Resources"
python3 "$project_root/scripts/stage-bundled-media.py" --dest "$app_dir/Contents/Resources/media"

# This bundle is generated from the exact Cargo.lock closure. Any dependency without a
# reproducible source identity and license record stops packaging before an archive is emitted.
python3 "$project_root/scripts/stage-rust-dependency-licenses.py" \
  --project-root "$project_root" \
  --package neoflash-editor \
  --dest "$app_dir/Contents/Resources/licenses/rust" \
  --license-cache "$project_root/target/rust-license-text-cache" \
  --download-license-texts

# Normalize permissions and scrub Finder clutter / resource-fork xattrs before nested signing.
find "$app_dir" -name '.DS_Store' -delete
xattr -cr "$app_dir"
chmod -R u+rwX,go+rX "$app_dir"

# Finalize nested media signatures before recording their distributed whole-file hashes.
for dylib in "$app_dir/Contents/Resources/media/lib"/*.dylib; do
  [ -f "$dylib" ] || continue
  codesign --force --sign - "$dylib"
done
for helper in "$app_dir/Contents/Resources/media/bin"/*; do
  [ -f "$helper" ] || continue
  codesign --force --sign - "$helper"
done

# The full-codec media helper is intentionally retained. Every build refreshes and verifies its
# post-signing payload hashes. The exact source/provenance closure and compressed redistribution
# bundle are release-only work that requires --beta-release.
mkdir -p "$(dirname "$source_archive_stage")"
if [ "$beta_release" -eq 1 ]; then
  python3 "$project_root/scripts/bundled-media-provenance.py" \
    --media-root "$app_dir/Contents/Resources/media" \
    --cache-dir "$project_root/target/bundled-media-source-cache" \
    --output-dir "$source_bundle_dir" \
    --archive "$source_archive_stage" \
    --report "$source_report" \
    --refresh-staged-hashes \
    --download
  mv "$source_archive_stage" "$source_archive_path"
else
  python3 "$project_root/scripts/bundled-media-provenance.py" \
    --media-root "$app_dir/Contents/Resources/media" \
    --report "$source_report" \
    --refresh-staged-hashes \
    --local-payload-only
fi

if [ "$beta_release" -eq 1 ]; then
  cat > "$app_dir/Contents/Resources/LICENSES-AND-SOURCE.txt" <<NOTICE
NeoFlash ${version} — Licenses and bundled-media source
========================================================

NeoFlash is free and open-source software licensed under MIT OR Apache-2.0.
The complete NeoFlash license texts are in Resources/licenses/neoflash/.

Notices for adapted algorithms and other third-party material are in
Resources/THIRD_PARTY_NOTICES.txt. Exact Rust dependency license records, versions,
Cargo.lock checksums and packaged license evidence are in Resources/licenses/rust/.

NeoFlash ships full-codec FFmpeg/FFprobe helper programs under GPL-3.0-or-later.
Their component notices and license texts are in Resources/media/licenses/ and
their exact provenance is in Resources/media/provenance/.

The complete, hash-verified corresponding-source bundle for the shipped media
helpers is distributed beside this application as:

  $source_archive_name

Verify the application archives and that source bundle with:

  NeoFlash-${version}-SHA256SUMS.txt
NOTICE
else
  cat > "$app_dir/Contents/Resources/LICENSES-AND-SOURCE.txt" <<NOTICE
NeoFlash ${version} — Local Apple Silicon application build
===========================================================

NeoFlash is free and open-source software licensed under MIT OR Apache-2.0.
The complete NeoFlash license texts are in Resources/licenses/neoflash/.

Notices for adapted algorithms and other third-party material are in
Resources/THIRD_PARTY_NOTICES.txt. Exact Rust dependency license records, versions,
Cargo.lock checksums and packaged license evidence are in Resources/licenses/rust/.

NeoFlash ships full-codec FFmpeg/FFprobe helper programs under GPL-3.0-or-later.
Their component notices, license texts and exact provenance are in Resources/media/.

This command intentionally built only the local Apple Silicon NeoFlash.app. Before
redistribution, explicitly create and verify the complete Beta release set with:

  ./scripts/package-macos.sh release --beta-release

That mode produces the corresponding-source archive, ZIP, DMG and SHA256SUMS beside
the application. Do not redistribute this app-only development build as a release.
NOTICE
fi
cat > "$app_dir/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>NeoFlash</string>
<key>CFBundleDisplayName</key><string>NeoFlash</string>
<key>CFBundleIdentifier</key><string>org.neoflash.editor</string>
<key>CFBundleExecutable</key><string>neoflash-editor</string>
$icon_plist_keys
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$build_number</string>
<key>NeoFlashGitCommit</key><string>$commit</string>
<key>NeoFlashBuildProfile</key><string>$profile</string>
<key>LSMinimumSystemVersion</key><string>15.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSAppleEventsUsageDescription</key><string>NeoFlash uses Adobe After Effects to save editable compositions when you export an After Effects project.</string>
<key>NSPrincipalClass</key><string>NSApplication</string>
<key>UTExportedTypeDeclarations</key>
<array>
  <dict>
    <key>UTTypeIdentifier</key><string>app.neoflash.project</string>
    <key>UTTypeDescription</key><string>NeoFlash Document</string>
    <key>UTTypeConformsTo</key>
    <array>
      <string>public.data</string>
      <string>public.composite-content</string>
    </array>
    <key>UTTypeIconFile</key><string>AppIcon</string>
    <key>UTTypeTagSpecification</key>
    <dict>
      <key>public.filename-extension</key>
      <array>
        <string>nflash</string>
      </array>
      <key>public.mime-type</key>
      <array>
        <string>application/vnd.neoflash.project+json</string>
      </array>
    </dict>
  </dict>
</array>
<key>UTImportedTypeDeclarations</key>
<array>
  <dict>
    <key>UTTypeIdentifier</key><string>com.adobe.actionscript-source</string>
    <key>UTTypeDescription</key><string>ActionScript Source</string>
    <key>UTTypeConformsTo</key>
    <array>
      <string>public.source-code</string>
      <string>public.plain-text</string>
    </array>
    <key>UTTypeTagSpecification</key>
    <dict>
      <key>public.filename-extension</key>
      <array>
        <string>as</string>
      </array>
      <key>public.mime-type</key>
      <array>
        <string>text/x-actionscript</string>
        <string>application/x-actionscript</string>
      </array>
    </dict>
  </dict>
</array>
<key>CFBundleDocumentTypes</key>
<array>
  <dict>
    <key>CFBundleTypeName</key><string>NeoFlash Document</string>
    <key>CFBundleTypeRole</key><string>Editor</string>
    <key>LSHandlerRank</key><string>Owner</string>
    <key>LSItemContentTypes</key>
    <array>
      <string>app.neoflash.project</string>
    </array>
    <key>CFBundleTypeExtensions</key>
    <array>
      <string>nflash</string>
    </array>
    <key>CFBundleTypeIconFile</key><string>AppIcon</string>
  </dict>
  <dict>
    <key>CFBundleTypeName</key><string>ActionScript Source</string>
    <key>CFBundleTypeRole</key><string>Editor</string>
    <key>LSHandlerRank</key><string>Alternate</string>
    <key>LSItemContentTypes</key>
    <array>
      <string>com.adobe.actionscript-source</string>
      <string>com.apple.applesingle-archive</string>
      <string>public.source-code</string>
      <string>public.script</string>
      <string>public.plain-text</string>
    </array>
    <key>CFBundleTypeExtensions</key>
    <array>
      <string>as</string>
    </array>
  </dict>
  <!-- FLA may have only a dynamic UTI. LSItemContentTypes would override
       the extension and legacy file type, so register this separately. -->
  <dict>
    <key>CFBundleTypeName</key><string>Flash Authoring Document</string>
    <key>CFBundleTypeRole</key><string>Editor</string>
    <key>LSHandlerRank</key><string>Alternate</string>
    <key>CFBundleTypeExtensions</key><array><string>fla</string></array>
    <key>CFBundleTypeOSTypes</key><array><string>SPA </string></array>
  </dict>
  <dict>
    <key>CFBundleTypeName</key><string>Flash &amp; Design Interchange Documents</string>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>LSHandlerRank</key><string>Alternate</string>
    <key>LSItemContentTypes</key>
    <array>
      <string>com.apple.applesingle-archive</string>
      <string>com.adobe.actionscript-source</string>
      <string>public.source-code</string>
      <string>public.script</string>
      <string>public.plain-text</string>
      <string>public.data</string>
      <string>public.content</string>
      <string>public.item</string>
      <string>public.folder</string>
      <string>public.archive</string>
      <string>com.adobe.pdf</string>
      <string>com.adobe.illustrator.ai-image</string>
      <string>com.adobe.encapsulated-postscript</string>
      <string>com.adobe.photoshop-image</string>
      <string>public.svg-image</string>
    </array>
    <key>CFBundleTypeExtensions</key>
    <array>
      <string>xfl</string>
      <string>as</string>
      <string>swf</string>
      <string>swc</string>
      <string>fig</string>
      <string>figma</string>
      <string>svg</string>
      <string>psd</string>
      <string>psb</string>
      <string>pdf</string>
      <string>ai</string>
      <string>eps</string>
      <string>fxg</string>
    </array>
  </dict>
</array>
</dict></plist>
PLIST
plutil -lint "$app_dir/Contents/Info.plist" >/dev/null
find "$app_dir" -name '.DS_Store' -delete
xattr -cr "$app_dir"
chmod -R u+rwX,go+rX "$app_dir"
codesign --force --sign - "$app_dir/Contents/MacOS/neoflash-editor"
codesign --force --sign - "$app_dir"
codesign --verify --deep --strict --verbose=2 "$app_dir"
bad_perms="$(find "$app_dir" \( -type d ! -perm -0555 -o -type f ! -perm -0444 \))"
if [ -n "$bad_perms" ]; then
  printf 'Bundle contains non-world-readable paths:\n%s\n' "$bad_perms" >&2
  exit 1
fi
ds_store_hits="$(find "$app_dir" -name '.DS_Store')"
if [ -n "$ds_store_hits" ]; then
  printf 'Bundle contains .DS_Store clutter:\n%s\n' "$ds_store_hits" >&2
  exit 1
fi
# Signing the outer bundle must not change nested media bytes certified above. Local app
# builds verify the staged payload only; complete source-closure auditing remains release-only.
if [ "$beta_release" -eq 1 ]; then
  python3 "$project_root/scripts/bundled-media-provenance.py" \
    --media-root "$app_dir/Contents/Resources/media" \
    --cache-dir "$project_root/target/bundled-media-source-cache" \
    --report "$work_root/media-provenance-final.json" \
    --download
else
  python3 "$project_root/scripts/bundled-media-provenance.py" \
    --media-root "$app_dir/Contents/Resources/media" \
    --report "$work_root/media-provenance-final.json" \
    --local-payload-only
fi

if [ "$beta_release" -eq 0 ]; then
  mkdir -p "$dist_dir"
  tx_dir="$(mktemp -d "$dist_dir/.package-macos-tx.XXXXXX")"
  incoming_dir="$tx_dir/incoming"
  backup_dir="$tx_dir/backup"
  mkdir -p "$incoming_dir" "$backup_dir"
  forward_swap_mv "$app_dir" "$incoming_dir/NeoFlash.app"

  commit_started=1
  [ ! -e "$final_app_dir" ] || forward_swap_mv "$final_app_dir" "$backup_dir/NeoFlash.app"
  [ ! -e "$final_studio_app_dir" ] || forward_swap_mv "$final_studio_app_dir" "$backup_dir/NeoFlash UI Studio.app"
  [ ! -e "$final_zip_path" ] || forward_swap_mv "$final_zip_path" "$backup_dir/$(basename "$final_zip_path")"
  [ ! -e "$final_dmg_path" ] || forward_swap_mv "$final_dmg_path" "$backup_dir/$(basename "$final_dmg_path")"
  [ ! -e "$final_source_archive_path" ] || forward_swap_mv "$final_source_archive_path" "$backup_dir/$source_archive_name"
  [ ! -e "$final_sums_path" ] || forward_swap_mv "$final_sums_path" "$backup_dir/$(basename "$final_sums_path")"
  forward_swap_mv "$incoming_dir/NeoFlash.app" "$final_app_dir"
  rm -f "$dist_dir/.DS_Store"
  commit_complete=1
  package_complete=1

  /bin/rm -rf "$tx_dir"
  tx_dir=""
  trap - EXIT HUP INT TERM
  /bin/rm -rf "$work_root"
  printf '%s\n' "$final_app_dir"
  printf '%s\n' 'App-only build complete; ZIP, DMG, corresponding source and SHA256SUMS were not produced.'
  exit 0
fi

ditto -c -k --norsrc --keepParent "$app_dir" "$zip_path"
command -v hdiutil >/dev/null 2>&1 || {
  printf '%s\n' 'hdiutil is required for the macOS release DMG.' >&2
  exit 1
}
# Drag-to-install layout: the app, an Applications link, the licence/source notice
# and the NeoFlash volume icon. Every step is required for a complete release set.
rm -rf "$dmg_stage" "$dmg_rw"
mkdir -p "$dmg_stage"
ditto --norsrc "$app_dir" "$dmg_stage/NeoFlash.app"
cp "$app_dir/Contents/Resources/LICENSES-AND-SOURCE.txt" "$dmg_stage/Licenses and source.txt"
ln -s /Applications "$dmg_stage/Applications"
cp "$icon_src/NeoFlash.icns" "$dmg_stage/.VolumeIcon.icns"
find "$dmg_stage" -name '.DS_Store' -delete
hdiutil create -volname "NeoFlash ${version}" -srcfolder "$dmg_stage" -ov -format UDRW "$dmg_rw" >/dev/null
dmg_mount="$(mktemp -d "${TMPDIR:-/tmp}/neoflash-dmg.XXXXXX")"
dmg_attached=1
hdiutil attach "$dmg_rw" -nobrowse -noautoopen -mountpoint "$dmg_mount" >/dev/null
SetFile -a C "$dmg_mount" 2>/dev/null \
  || xattr -wx com.apple.FinderInfo 0000000000000000040000000000000000000000000000000000000000000000 "$dmg_mount"
find "$dmg_mount" -name '.DS_Store' -delete 2>/dev/null || true
hdiutil detach "$dmg_mount" >/dev/null \
  || hdiutil detach -force "$dmg_mount" >/dev/null
dmg_attached=0
rmdir "$dmg_mount"
dmg_mount=""
hdiutil convert "$dmg_rw" -format UDZO -ov -o "$dmg_path" >/dev/null
rm -rf "$dmg_stage" "$dmg_rw"
codesign --force --sign - "$dmg_path"
codesign --verify --verbose=2 "$dmg_path"
(
  cd "$work_root"
  shasum -a 256 \
    "$(basename "$zip_path")" \
    "$(basename "$dmg_path")" \
    "$(basename "$source_archive_path")" \
    > "$(basename "$sums_path")"
  shasum -a 256 -c "$(basename "$sums_path")" >/dev/null
)

if [ "${NEOFLASH_PACKAGE_UI_STUDIO:-0}" = "1" ]; then
  mkdir -p "$studio_app_dir/Contents/MacOS" "$studio_app_dir/Contents/Resources/licenses"
  cp "$app_binary" "$studio_app_dir/Contents/MacOS/neoflash-ui-studio"
  cp THIRD_PARTY_NOTICES.txt "$studio_app_dir/Contents/Resources/THIRD_PARTY_NOTICES.txt"
  ditto "$app_dir/Contents/Resources/licenses" "$studio_app_dir/Contents/Resources/licenses"
  install_app_icon "$studio_app_dir/Contents/Resources"
  cat > "$studio_app_dir/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>NeoFlash UI Studio</string>
<key>CFBundleDisplayName</key><string>NeoFlash UI Studio</string>
<key>CFBundleIdentifier</key><string>org.neoflash.ui-studio</string>
<key>CFBundleExecutable</key><string>neoflash-ui-studio</string>
$icon_plist_keys
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$build_number</string>
<key>NeoFlashGitCommit</key><string>$commit</string>
<key>NeoFlashBuildProfile</key><string>$profile</string>
<key>LSMinimumSystemVersion</key><string>15.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
  plutil -lint "$studio_app_dir/Contents/Info.plist" >/dev/null
  find "$studio_app_dir" -name '.DS_Store' -delete
  xattr -cr "$studio_app_dir"
  chmod -R u+rwX,go+rX "$studio_app_dir"
  codesign --force --deep --sign - "$studio_app_dir"
fi

# Promote the validated release set into dist/ atomically with backup/rollback.
mkdir -p "$dist_dir"
tx_dir="$(mktemp -d "$dist_dir/.package-macos-tx.XXXXXX")"
incoming_dir="$tx_dir/incoming"
backup_dir="$tx_dir/backup"
mkdir -p "$incoming_dir" "$backup_dir"
forward_swap_mv "$app_dir" "$incoming_dir/NeoFlash.app"
forward_swap_mv "$zip_path" "$incoming_dir/$(basename "$final_zip_path")"
forward_swap_mv "$dmg_path" "$incoming_dir/$(basename "$final_dmg_path")"
forward_swap_mv "$source_archive_path" "$incoming_dir/$source_archive_name"
forward_swap_mv "$sums_path" "$incoming_dir/$(basename "$final_sums_path")"
if [ "${NEOFLASH_PACKAGE_UI_STUDIO:-0}" = "1" ]; then
  forward_swap_mv "$studio_app_dir" "$incoming_dir/NeoFlash UI Studio.app"
fi
(
  cd "$incoming_dir"
  shasum -a 256 -c "$(basename "$final_sums_path")" >/dev/null
)

commit_started=1
[ ! -e "$final_app_dir" ] || forward_swap_mv "$final_app_dir" "$backup_dir/NeoFlash.app"
[ ! -e "$final_studio_app_dir" ] || forward_swap_mv "$final_studio_app_dir" "$backup_dir/NeoFlash UI Studio.app"
[ ! -e "$final_zip_path" ] || forward_swap_mv "$final_zip_path" "$backup_dir/$(basename "$final_zip_path")"
[ ! -e "$final_dmg_path" ] || forward_swap_mv "$final_dmg_path" "$backup_dir/$(basename "$final_dmg_path")"
[ ! -e "$final_source_archive_path" ] || forward_swap_mv "$final_source_archive_path" "$backup_dir/$source_archive_name"
[ ! -e "$final_sums_path" ] || forward_swap_mv "$final_sums_path" "$backup_dir/$(basename "$final_sums_path")"

forward_swap_mv "$incoming_dir/NeoFlash.app" "$final_app_dir"
forward_swap_mv "$incoming_dir/$(basename "$final_zip_path")" "$final_zip_path"
forward_swap_mv "$incoming_dir/$(basename "$final_dmg_path")" "$final_dmg_path"
forward_swap_mv "$incoming_dir/$source_archive_name" "$final_source_archive_path"
forward_swap_mv "$incoming_dir/$(basename "$final_sums_path")" "$final_sums_path"
if [ "${NEOFLASH_PACKAGE_UI_STUDIO:-0}" = "1" ]; then
  forward_swap_mv "$incoming_dir/NeoFlash UI Studio.app" "$final_studio_app_dir"
fi
rm -f "$dist_dir/.DS_Store"
(
  cd "$dist_dir"
  shasum -a 256 -c "$(basename "$final_sums_path")" >/dev/null
)

commit_complete=1
package_complete=1
/bin/rm -rf "$tx_dir"
tx_dir=""
trap - EXIT HUP INT TERM
/bin/rm -rf "$work_root"
printf '%s\n' "$final_app_dir"
if [ "${NEOFLASH_PACKAGE_UI_STUDIO:-0}" = "1" ]; then
  printf '%s\n' "$final_studio_app_dir"
fi

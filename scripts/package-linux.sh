#!/usr/bin/env bash
# Fail-closed Ubuntu 24.04-compatible Linux x64 Technical Preview packaging (T-289 / T-511).
set -euo pipefail

default_project_root="$(cd "$(dirname "$0")/.." && pwd)"
project_root="${NEOFLASH_PACKAGE_PROJECT_ROOT:-$default_project_root}"
cd "$project_root"

profile="${1:-release}"
case "$profile" in
  release|debug) ;;
  *) printf '%s\n' 'Usage: scripts/package-linux.sh [release|debug]' >&2; exit 2 ;;
esac

if [ -n "$(git status --porcelain=v1 --untracked-files=all)" ]; then
  printf '%s\n' 'Refusing to package source files that do not exactly match HEAD.' >&2
  exit 1
fi
if [ "$(git rev-parse --is-shallow-repository)" = "true" ]; then
  printf '%s\n' 'Refusing to package a shallow checkout: the real build number is unavailable.' >&2
  exit 1
fi

version="0.1.0-beta.2"
package_name="NeoFlash-${version}-linux-x64-preview"
commit="$(git rev-parse --verify HEAD)"
build_number="$(git rev-list --count HEAD)"
dist_dir="${NEOFLASH_DIST_DIR:-$project_root/dist}"
work_parent="$project_root/target/package-linux"
mkdir -p "$work_parent"
run_dir="$(mktemp -d "$work_parent/run.XXXXXX")"
stage_dir="$run_dir/$package_name"
rust_licenses="$run_dir/rust-licenses"
out_dir="$run_dir/out"
mkdir -p "$out_dir"

checksum_name="NeoFlash-${version}-linux-x64-SHA256SUMS.txt"
staged_archive="$out_dir/$package_name.tar.gz"
staged_source="$out_dir/NeoFlash-${version}-portable-media-corresponding-source.tar.xz"
staged_checksum="$out_dir/$checksum_name"

final_archive_path="$dist_dir/$package_name.tar.gz"
media_root="${NEOFLASH_LINUX_MEDIA_ROOT:-$project_root/target/bundled-media/linux-x64}"
media_source_archive="${NEOFLASH_LINUX_MEDIA_SOURCE_ARCHIVE:-$project_root/target/bundled-media/NeoFlash-${version}-portable-media-corresponding-source.tar.xz}"

cleanup_run_dir() {
  if [ -n "${run_dir:-}" ] && [ -d "$run_dir" ]; then
    rm -rf "$run_dir"
  fi
}
trap cleanup_run_dir EXIT

export CARGO_TARGET_DIR="$project_root/target"
export NEOFLASH_GIT_COMMIT="$commit" NEOFLASH_BUILD_NUMBER="$build_number"

./scripts/build-web.sh
if [ "$profile" = release ]; then
  cargo build --locked --release -p neoflash-editor --target-dir "$project_root/target"
else
  cargo build --locked -p neoflash-editor --target-dir "$project_root/target"
fi
executable="$project_root/target/$profile/neoflash-editor"
[ -x "$executable" ] || { printf 'Expected Linux executable not found: %s\n' "$executable" >&2; exit 1; }

python3 "$project_root/scripts/stage-rust-dependency-licenses.py" \
  --project-root "$project_root" \
  --package neoflash-editor \
  --dest "$rust_licenses" \
  --license-cache "$project_root/target/rust-license-text-cache" \
  --download-license-texts

python3 "$project_root/scripts/package-portable.py" all \
  --platform linux-x64 \
  --project-root "$project_root" \
  --version "$version" \
  --profile "$profile" \
  --commit "$commit" \
  --build-number "$build_number" \
  --executable "$executable" \
  --verify-executable-cli \
  --runtime-dir "$project_root/target/web-runtime" \
  --media-root "$media_root" \
  --media-source-archive "$media_source_archive" \
  --rust-licenses "$rust_licenses" \
  --stage-dir "$stage_dir" \
  --package-name "$package_name" \
  --archive "$staged_archive" \
  --source-output "$staged_source" \
  --checksum-file "$staged_checksum" >/dev/null

staged_deb="$(./scripts/package-linux-deb.sh "$stage_dir" "$out_dir")"
deb_name="$(basename "$staged_deb")"
python3 - "$staged_deb" "$staged_checksum" <<'PY'
import hashlib
import sys
from pathlib import Path

deb = Path(sys.argv[1])
sums = Path(sys.argv[2])
digest = hashlib.sha256(deb.read_bytes()).hexdigest()
lines = [line for line in sums.read_text(encoding="utf-8").splitlines() if line.strip()]
lines.append(f"{digest}  {deb.name}")
sums.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
PY

appimage_name=""
if [ -n "${NEOFLASH_APPIMAGETOOL:-}" ] || command -v appimagetool >/dev/null 2>&1; then
  staged_appimage="$(./scripts/package-linux-appimage.sh "$stage_dir" "$out_dir" "$staged_checksum")"
  appimage_name="$(basename "$staged_appimage")"
fi

python3 "$project_root/scripts/package-portable.py" promote-release \
  --project-root "$project_root" \
  --staged-out-dir "$out_dir" \
  --dist-dir "$dist_dir" \
  --checksum-name "$checksum_name" >/dev/null

trap - EXIT
rm -rf "$run_dir"
if [ -n "$appimage_name" ]; then
  printf '%s\n' "$dist_dir/$deb_name" "$dist_dir/$appimage_name" "$final_archive_path"
else
  printf '%s\n' "$dist_dir/$deb_name" "$final_archive_path"
fi

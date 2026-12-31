#!/usr/bin/env bash
# Packages the release build as an AppImage: packaging/appimage.sh [output directory]
set -euo pipefail

cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
output=$(realpath -m "${1:-$target/package}")
name=Tuuwa-x86_64.AppImage

# Both are pinned, as they end up in what users run.
tool_url=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
tool_sha256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

download() {
    curl --proto '=https' --retry 3 -sSfL -o "$3" "$1"
    echo "$2  $3" | sha256sum --check --quiet
}
download "$tool_url" "$tool_sha256" "$work/appimagetool"
download "$runtime_url" "$runtime_sha256" "$work/runtime"
chmod +x "$work/appimagetool"

cargo build --release --locked --bin tuuwa

# The program looks for its libraries in its own directory.
app=$work/Tuuwa.AppDir
install -Dm755 -t "$app/usr/lib/tuuwa" \
    "$target/release/tuuwa" \
    "$target/release/libonnxruntime.so" \
    "$target/release/libsherpa-onnx-c-api.so"
strip --strip-unneeded "$app"/usr/lib/tuuwa/tuuwa
install -Dm644 LICENSE "$app/usr/share/licenses/tuuwa/LICENSE"
install -Dm644 assets/tuuwa.desktop "$app/tuuwa.desktop"
install -Dm644 assets/icon.svg "$app/tuuwa.svg"
ln -s tuuwa.svg "$app/.DirIcon"
ln -s usr/lib/tuuwa/tuuwa "$app/AppRun"

mkdir -p "$output"
ARCH=x86_64 "$work/appimagetool" --appimage-extract-and-run --no-appstream \
    --runtime-file "$work/runtime" "$app" "$output/$name"
echo "$output/$name"

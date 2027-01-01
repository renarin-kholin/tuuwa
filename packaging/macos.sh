#!/usr/bin/env bash
# Packages the release build as a disk image: packaging/macos.sh [output directory]
set -euo pipefail

cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
output=${1:-$target/package}
# Capturing the sound of single apps needs this version. Also in Info.plist.
export MACOSX_DEPLOYMENT_TARGET=14.4

cargo build --release --locked --bin tuuwa

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/Tuuwa.app/Contents
mkdir -p "$app/MacOS" "$app/Resources"

# The program looks for its libraries in its own directory.
for file in tuuwa libonnxruntime.dylib libsherpa-onnx-c-api.dylib; do
    install -m755 "$target/release/$file" "$app/MacOS/$file"
done
strip -x "$app/MacOS/tuuwa"
install -m644 assets/icon.icns LICENSE "$app/Resources"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
sed "s/VERSION/$version/" packaging/Info.plist >"$app/Info.plist"

# Without a paid certificate, this only makes the app run at all.
codesign --force --sign - "$app"/MacOS/*.dylib
codesign --force --sign - "$work/Tuuwa.app"
codesign --verify --strict --deep "$work/Tuuwa.app"

ln -s /Applications "$work/Applications"
mkdir -p "$output"
hdiutil create -quiet -ov -fs HFS+ -format UDZO -volname Tuuwa \
    -srcfolder "$work" "$output/Tuuwa-arm64.dmg"
echo "$output/Tuuwa-arm64.dmg"

#!/bin/sh
# Builds dist/Brume.app. Needs Rust and the Xcode command line tools.
set -e
cd "$(dirname "$0")"
# Keeps the builder's folder names out of the app.
export RUSTFLAGS="--remap-path-prefix=$HOME=/build $RUSTFLAGS"
cargo build --release "$@"
A=dist/Brume.app/Contents
mkdir -p "$A/MacOS" "$A/Resources"
# Removed first: writing into the file of a running copy would crash it.
rm -f "$A/MacOS/brume"
cp target/release/brume "$A/MacOS/brume"
cp Info.plist "$A/Info.plist"
# The version is only kept in Cargo.toml.
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
plutil -replace CFBundleShortVersionString -string "$V" "$A/Info.plist"
plutil -replace CFBundleVersion -string "$V" "$A/Info.plist"
cp assets/Brume.icns assets/Assets.car "$A/Resources/"
# Left by versions before 0.3.
rm -rf "$A/PlugIns" "$A/Resources/BrumeDark.icns"
codesign --force --sign - dist/Brume.app
echo "Built dist/Brume.app"

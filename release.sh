#!/bin/sh
# Makes the files of a release: dist/Brume.dmg, dist/Brume.zip and its signature.
#   1. Set the new version in Cargo.toml and describe it at the top of CHANGELOG.md.
#   2. ./release.sh             builds and signs, publishes nothing.
#   3. ./release.sh --publish   also pushes the commit and a tag, and creates the GitHub release.
# Installed copies of Brume then offer the update by themselves.
set -e
cd "$(dirname "$0")"
KEY=${BRUME_KEY:-$HOME/.config/brume/update-key.pem}
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
NOTES=$(awk -v h="## $V" '$0==h{on=1;next} /^## /{on=0} on' CHANGELOG.md)
[ -n "$NOTES" ] || { echo "CHANGELOG.md has no section \"## $V\"."; exit 1; }
[ -f "$KEY" ] || { echo "The signing key $KEY is missing. Without it, installed copies refuse the update."; exit 1; }
if [ "$1" = --publish ]; then
    [ -z "$(git status --porcelain)" ] || { echo "Commit your changes first."; exit 1; }
    ! git rev-parse -q --verify "refs/tags/v$V" >/dev/null || { echo "v$V exists already. Raise the version in Cargo.toml."; exit 1; }
fi

cargo test --quiet
rm -rf dist
./build.sh
codesign --verify --deep --strict dist/Brume.app
! grep -q "$HOME" dist/Brume.app/Contents/MacOS/brume || { echo "The app contains the path of your home folder."; exit 1; }
ditto -ck --keepParent dist/Brume.app dist/Brume.zip
openssl=/usr/bin/openssl
$openssl dgst -sha256 -sign "$KEY" -out dist/Brume.zip.sig dist/Brume.zip
$openssl dgst -sha256 -verify assets/update.pem -signature dist/Brume.zip.sig dist/Brume.zip >/dev/null || { echo "The key does not match assets/update.pem."; exit 1; }

T=$(mktemp -d)
chmod 755 "$T"
cp -R dist/Brume.app "$T/"
ln -s /Applications "$T/Applications"
# hdiutil sometimes fails for a moment, so it gets three tries.
dmg() { hdiutil create -volname Brume -srcfolder "$T" -format UDZO -ov dist/Brume.dmg >/dev/null; }
dmg || { sleep 3; dmg; } || { sleep 10; dmg; }
hdiutil verify -quiet dist/Brume.dmg
rm -rf "$T"
echo "Brume $V is ready in dist/"

if [ "$1" = --publish ]; then
    git tag "v$V"
    git push origin HEAD "v$V"
    gh release create "v$V" dist/Brume.dmg dist/Brume.zip dist/Brume.zip.sig --verify-tag --title "Brume $V" --notes "$NOTES"
fi

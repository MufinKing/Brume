#!/bin/sh
# Installs or updates Brume in /Applications from its latest GitHub release.
#   curl -fsSL https://raw.githubusercontent.com/MufinKing/Brume/main/install.sh | sh
set -e
main() {
    from=${BRUME_FROM:-https://github.com/MufinKing/Brume/releases/latest/download}
    to=${BRUME_TO:-/Applications}
    [ "$(uname -s)" = Darwin ] || stop "Brume only runs on macOS."
    [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || stop "This build needs an Apple silicon Mac. On Intel, build Brume from source."
    v=$(sw_vers -productVersion)
    major=${v%%.*}; rest=${v#*.}; minor=${rest%%.*}
    [ "$major" -gt 15 ] || { [ "$major" -eq 15 ] && [ "$minor" -ge 4 ]; } || stop "Brume needs macOS 15.4 or later. This Mac has $v."
    ! pgrep -qf "$to/Brume.app/Contents/MacOS/brume" || stop "Quit Brume first, then run this again."

    t=$(mktemp -d)
    trap 'rm -rf "$t"' EXIT
    echo "Downloading Brume..."
    curl -fsSL "$from/Brume.zip" -o "$t/Brume.zip"
    curl -fsSL "$from/Brume.zip.sig" -o "$t/sig"
    cat > "$t/key.pem" <<'K'
-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEhZdbvPVrCjqSDRaHqOJRGfxrDcps
3TsdfF8PM/oF0G6cMlDqkXj/7O3FZpKke5XbP2xVRKJ8iLqKvV1I5cxSRw==
-----END PUBLIC KEY-----
K
    /usr/bin/openssl dgst -sha256 -verify "$t/key.pem" -signature "$t/sig" "$t/Brume.zip" >/dev/null 2>&1 || stop "The download is not signed by Brume's author. Nothing was installed."
    ditto -xk "$t/Brume.zip" "$t"
    codesign --verify --deep --strict "$t/Brume.app"
    [ ! -d "$to/Brume.app" ] || mv "$to/Brume.app" "$t/old.app"
    ditto "$t/Brume.app" "$to/Brume.app" || { rm -rf "$to/Brume.app"; [ ! -d "$t/old.app" ] || mv "$t/old.app" "$to/Brume.app"; stop "Brume could not be copied to $to."; }
    echo "Brume $(plutil -extract CFBundleShortVersionString raw "$to/Brume.app/Contents/Info.plist") is in $to."
}
stop() { echo "$1" >&2; exit 1; }
main

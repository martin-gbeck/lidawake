#!/bin/sh
# Build LidAwake, put it in your own Applications folder and open it.
# Never needs an administrator password.
#
# LIDAWAKE_INSTALL_DIR  where the app goes (default: ~/Applications)
# LIDAWAKE_NO_OPEN=1    install without opening the app
set -eu
cd "$(dirname "$0")"

fail() {
    printf '\n%s\n' "$1" >&2
    exit 1
}

[ "$(uname -s)" = Darwin ] || fail "LidAwake only works on a Mac."
[ "$(sw_vers -productVersion | cut -d. -f1)" -ge 14 ] || fail "LidAwake needs macOS 14 or later. Update macOS first."
xcode-select -p >/dev/null 2>&1 || fail "Apple's Command Line Tools are missing. Run this, click Install in the window that opens, wait until it is done, then run ./install.sh again:

    xcode-select --install"

# A Terminal window opened before Rust was installed does not know where it is.
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null 2>&1 || fail "Rust is missing. Install it from https://rustup.rs, then run ./install.sh again."

echo "Building LidAwake. The first time takes a minute or a few."
cargo build --release --locked --target-dir target || fail "The build failed. If the message above mentions the Rust version, run 'rustup update' and try again."

version="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
install_dir="${LIDAWAKE_INSTALL_DIR:-$HOME/Applications}"
new="target/Lidawake.app"

rm -rf "$new"
mkdir -p "$new/Contents/MacOS" "$new/Contents/Resources"
cp target/release/lidawake "$new/Contents/MacOS/lidawake"
cp LICENSE "$new/Contents/Resources/LICENSE"
cat > "$new/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Lidawake</string>
    <key>CFBundleDisplayName</key><string>LidAwake</string>
    <key>CFBundleIdentifier</key><string>com.martingbeck.lidawake</string>
    <key>CFBundleExecutable</key><string>lidawake</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSUIElement</key><true/>
    <key>NSAppSleepDisabled</key><true/>
</dict>
</plist>
PLIST
# Signed for this Mac only (ad hoc), which is all an app you built yourself needs.
codesign --force --sign - "$new" || fail "macOS could not sign the app."

mkdir -p "$install_dir" 2>/dev/null && [ -w "$install_dir" ] ||
    fail "Cannot write to $install_dir. Run ./install.sh without LIDAWAKE_INSTALL_DIR to use your own Applications folder."
# The real path, so a trailing slash or a link can't hide a running copy below.
install_dir="$(cd "$install_dir" && pwd -P)"
app="$install_dir/Lidawake.app"

# Let a running copy put lid sleep back on before it is replaced. Only the
# installed app is asked to quit; its helper process ends with it.
running="$app/Contents/MacOS/lidawake"
for pid in $(pgrep -u "$(id -u)" -x lidawake || true); do
    case "$(ps -o command= -p "$pid")" in
        "$running __watchdog"*) ;;
        "$running"*) kill "$pid" 2>/dev/null || true
            tries=0
            while kill -0 "$pid" 2>/dev/null; do
                tries=$((tries + 1))
                [ "$tries" -le 20 ] || fail "LidAwake is still running. Quit it from its menu, then run ./install.sh again."
                sleep 0.5
            done ;;
    esac
done
rm -rf "$app"
cp -R "$new" "$app"

echo "Installed: $app"
if [ -z "${LIDAWAKE_NO_OPEN:-}" ]; then
    open "$app"
    echo "LidAwake is open: look for the rounded square in the menu bar."
fi

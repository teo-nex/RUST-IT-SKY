#!/bin/bash
# Build the reviewed Rust application on macOS, with no downloaded runtime assets.
set -euo pipefail
out="${1:?pass a new absolute path ending in .app}"
[[ "$out" == /*.app && ! -e "$out" && ! -L "$out" ]] || { echo "Choose a new absolute .app path" >&2; exit 1; }
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$PWD/target"
cargo build --offline --locked --release
stage=$(mktemp -d "$CARGO_TARGET_DIR/bundle.XXXXXX")
app="$stage/Sky Todos.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$stage/AppIcon.iconset"
cp "$CARGO_TARGET_DIR/release/sky-todos" "$app/Contents/MacOS/SkyTodos"
cp original/license.md "$app/Contents/Resources/TodoMVC-license.md"
swift bench/icon.swift "$stage/AppIcon.iconset"
iconutil -c icns "$stage/AppIcon.iconset" -o "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Sky Todos</string>
<key>CFBundleDisplayName</key><string>Sky Todos</string>
<key>CFBundleExecutable</key><string>SkyTodos</string>
<key>CFBundleIdentifier</key><string>local.skyswarm.todos</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleIconFile</key><string>AppIcon</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
mv -n "$app" "$out"
test ! -e "$app"
echo "$out"

#!/bin/bash
# Turns the finished binary into a Mac app: packaging/mac.sh <program> <target folder>
set -euo pipefail
app="$2/Neverhush.app/Contents"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p "$app/MacOS" "$app/Resources"
cp "$1" "$app/MacOS/Neverhush"
set=$(mktemp -d)/app.iconset
mkdir "$set"
for s in 16 32 128 256 512; do
  sips -z $s $s packaging/app.png --out "$set/icon_${s}x$s.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) packaging/app.png --out "$set/icon_${s}x$s@2x.png" >/dev/null
done
iconutil -c icns "$set" -o "$app/Resources/app.icns"
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Neverhush</string>
  <key>CFBundleIdentifier</key><string>app.neverhush.player</string>
  <key>CFBundleExecutable</key><string>Neverhush</string>
  <key>CFBundleIconFile</key><string>app</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>So that Spotify on your phone or computer can find Neverhush.</string>
  <key>NSBonjourServices</key><array><string>_spotify-connect._tcp</string></array>
</dict></plist>
PLIST
# Without a paid developer account only this simple signature is possible. With none at all the app would not start.
codesign --force --sign - "$2/Neverhush.app"
codesign --verify --strict "$2/Neverhush.app"

#!/usr/bin/env bash
# Wrap the release binary in target/release/TailRemote.app, ad-hoc signed.
# As a bundle, the Accessibility permission belongs to the app instead of to
# whatever terminal launched it. Ad-hoc signatures are identified by hash, so
# each rebuild needs the permission again (make install resets it).
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=target/release/TailRemote.app

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/tailremote "$app/Contents/MacOS/tailremote"
cp assets/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>TailRemote</string>
  <key>CFBundleDisplayName</key><string>TailRemote</string>
  <key>CFBundleIdentifier</key><string>io.github.ruivalim.tailremote-client</string>
  <key>CFBundleExecutable</key><string>tailremote</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - --identifier io.github.ruivalim.tailremote-client "$app"
echo "built $app"

#!/usr/bin/env bash
# Regenerate the icon files from assets/icon.svg (macOS only: uses AppKit's
# SVG renderer and iconutil). Output is committed, so only run this after
# editing the SVG.
set -euo pipefail
cd "$(dirname "$0")/.."

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
iconset="$tmp/AppIcon.iconset"
mkdir "$iconset"

render() { swift scripts/render-icon.swift assets/icon.svg "$2" "$1"; }

for s in 16 32 128 256 512; do
  render "$s" "$iconset/icon_${s}x${s}.png"
  render "$((s * 2))" "$iconset/icon_${s}x${s}@2x.png"
done
iconutil -c icns -o assets/AppIcon.icns "$iconset"
cp "$iconset/icon_256x256.png" assets/icon-256.png
echo "wrote assets/AppIcon.icns and assets/icon-256.png"

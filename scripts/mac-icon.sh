#!/usr/bin/env bash
# assets/mac/icon.svg -> AppIcon.icns and document.svg -> Document.icns (16 to 512 pt, 1x and 2x), with what macOS and
# its command line tools carry: AppKit draws the SVG, iconutil packs it. The .icns files are committed, so only a
# change of a picture needs this. Usage: scripts/mac-icon.sh [folder to keep the PNGs in]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/se-icon.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/draw.swift" <<'SWIFT'
import AppKit
let a = CommandLine.arguments
guard let large = NSImage(contentsOfFile: a[1]), let small = NSImage(contentsOfFile: a[3]) else { fatalError("cannot read the SVG") }
for pt in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let px = pt * scale
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
                                   hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            .retagging(with: .sRGB)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        NSGraphicsContext.current!.imageInterpolation = .high
        (px <= 32 ? small : large).draw(in: NSRect(x: 0, y: 0, width: px, height: px))
        NSGraphicsContext.restoreGraphicsState()
        let name = scale == 1 ? "icon_\(pt)x\(pt).png" : "icon_\(pt)x\(pt)@2x.png"
        try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[2] + "/" + name))
    }
}
SWIFT
xcrun swiftc -o "$tmp/draw" "$tmp/draw.swift"
icns() { # svg, small svg, name
  mkdir "$tmp/$3.iconset"
  "$tmp/draw" "$1" "$tmp/$3.iconset" "$2"
  iconutil -c icns -o "$root/assets/mac/$3.icns" "$tmp/$3.iconset"
  if [ -n "$keep" ]; then mkdir -p "$keep/$3" && cp "$tmp/$3.iconset"/*.png "$keep/$3/"; fi
  ls -l "$root/assets/mac/$3.icns"
}
# up to 32 px: a bigger letter, or it is a smudge
sed 's/scale(0.64)/scale(0.95)/' "$root/assets/mac/icon.svg" > "$tmp/small.svg"
keep=${1:-}
icns "$root/assets/mac/icon.svg" "$tmp/small.svg" AppIcon
icns "$root/assets/mac/document.svg" "$root/assets/mac/document.svg" Document

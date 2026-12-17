#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="$APP_DIR/dist"
BUNDLE="$DIST_DIR/Meetily Pro Rebuild.app"
BIN_SRC="$APP_DIR/target/release/meetily-pro-rebuild"

if [[ ! -x "$BIN_SRC" ]]; then
  echo "Building release binary..."
  (cd "$APP_DIR" && cargo build --release)
fi

rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS" "$BUNDLE/Contents/Resources"

cp "$BIN_SRC" "$BUNDLE/Contents/MacOS/MeetilyProRebuild"
chmod +x "$BUNDLE/Contents/MacOS/MeetilyProRebuild"

# Generate an original monochrome geometric app icon (.icns) using Python + iconutil
ICONSET="$(mktemp -d)/app_icon.iconset"
mkdir -p "$ICONSET"
python3 - "$ICONSET" <<'PY'
import os, struct, zlib, sys

out_dir = sys.argv[1]

def write_png(path, size):
    w = h = size
    rows = []
    r_corner = size * 0.22
    for y in range(h):
        row = bytearray([0])
        for x in range(w):
            # Rounded square mask
            dx = max(0.0, max(r_corner - x, x - (w - 1 - r_corner)))
            dy = max(0.0, max(r_corner - y, y - (h - 1 - r_corner)))
            inside = (dx * dx + dy * dy) <= (r_corner * r_corner)
            if not inside:
                row.extend((0, 0, 0, 0))
                continue
            # Three centered white vertical waveform bars
            nx = (x - w / 2.0) / size
            ny = abs(y - h / 2.0) / size
            in_bar = (
                (abs(nx + 0.16) < 0.045 and ny < 0.16) or
                (abs(nx) < 0.045 and ny < 0.28) or
                (abs(nx - 0.16) < 0.045 and ny < 0.20)
            )
            if in_bar:
                row.extend((250, 250, 250, 255))
            else:
                row.extend((23, 23, 23, 255))
        rows.append(bytes(row))
    raw = b"".join(rows)
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)

for sz in [16, 32, 64, 128, 256, 512]:
    write_png(os.path.join(out_dir, f"icon_{sz}x{sz}.png"), sz)
    if sz <= 256:
        write_png(os.path.join(out_dir, f"icon_{sz}x{sz}@2x.png"), sz * 2)
PY

iconutil -c icns "$ICONSET" -o "$BUNDLE/Contents/Resources/app_icon.icns"
rm -rf "$(dirname "$ICONSET")"

cat > "$BUNDLE/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>English</string>
  <key>CFBundleDisplayName</key>
  <string>Meetily Pro Rebuild</string>
  <key>CFBundleExecutable</key>
  <string>MeetilyProRebuild</string>
  <key>CFBundleIconFile</key>
  <string>app_icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>pro.meetily.rebuild</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Meetily Pro Rebuild</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>1.11.2</string>
  <key>CFBundleVersion</key>
  <string>1.11.2</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>Meetily Pro Rebuild requests microphone access when live audio capture is enabled.</string>
  <key>NSAudioCaptureUsageDescription</key>
  <string>Meetily Pro Rebuild requests system audio capture access when live capture is enabled.</string>
  <key>NSScreenCaptureUsageDescription</key>
  <string>Meetily Pro Rebuild requests screen recording permission for system audio capture when enabled.</string>
</dict>
</plist>
PLIST

echo "Packaged macOS app bundle cleanly at: $BUNDLE"

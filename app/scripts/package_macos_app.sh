#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="$APP_DIR/dist"
BUNDLE="$DIST_DIR/OpenMeeting.app"
BIN_SRC="$APP_DIR/target/release/openmeeting"

if [[ ! -x "$BIN_SRC" ]]; then
  echo "Building release binary..."
  (cd "$APP_DIR" && RUSTFLAGS="--remap-path-prefix=$HOME=/home" cargo build --release)
fi

rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS" "$BUNDLE/Contents/Resources"

cp "$BIN_SRC" "$BUNDLE/Contents/MacOS/openmeeting"
chmod +x "$BUNDLE/Contents/MacOS/openmeeting"

# Bundle local WeSpeaker ONNX speaker diarization helper
if [[ -f "$APP_DIR/scripts/diarize.py" ]]; then
  cp "$APP_DIR/scripts/diarize.py" "$BUNDLE/Contents/Resources/diarize.py"
  chmod +x "$BUNDLE/Contents/Resources/diarize.py"
fi

swiftc -O "$APP_DIR/scripts/meeting_alert.swift" -o "$BUNDLE/Contents/MacOS/meeting_alert"
swiftc -parse-as-library -O "$APP_DIR/scripts/teams_audio.swift" -o "$BUNDLE/Contents/MacOS/teams_audio"

# Bundle compiled macOS Speech framework transcription helper
if [[ -x /usr/bin/swiftc ]]; then
  SPEECH_SRC="$(mktemp -d)/speech_transcribe.swift"
  cat > "$SPEECH_SRC" <<'SWIFT'
import Foundation
import Speech
guard CommandLine.arguments.count >= 2 else { exit(2) }
let fileUrl = URL(fileURLWithPath: CommandLine.arguments[1])
let localeId = CommandLine.arguments.count >= 3 ? CommandLine.arguments[2] : "en-US"
let sem = DispatchSemaphore(value: 0)
var authStatus = SFSpeechRecognizer.authorizationStatus()
if authStatus == .notDetermined {
    SFSpeechRecognizer.requestAuthorization { st in authStatus = st; sem.signal() }
    _ = sem.wait(timeout: .now() + 8)
}
guard authStatus == .authorized else {
    fputs("Speech recognition permission not granted. Enable Speech Recognition in System Settings > Privacy & Security.\n", stderr)
    exit(10)
}
guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: localeId)), recognizer.isAvailable else {
    fputs("Speech recognizer unavailable for locale \(localeId).\n", stderr)
    exit(11)
}
let req = SFSpeechURLRecognitionRequest(url: fileUrl)
req.shouldReportPartialResults = false
if recognizer.supportsOnDeviceRecognition { req.requiresOnDeviceRecognition = true }
var finalText = ""
var errMsg: String? = nil
let doneSem = DispatchSemaphore(value: 0)
recognizer.recognitionTask(with: req) { result, error in
    if let error = error { errMsg = error.localizedDescription; doneSem.signal(); return }
    if let result = result, result.isFinal { finalText = result.bestTranscription.formattedString; doneSem.signal() }
}
if doneSem.wait(timeout: .now() + 45) == .timedOut { fputs("Speech recognition timed out.\n", stderr); exit(12) }
if let err = errMsg { fputs("\(err)\n", stderr); exit(13) }
print(finalText)
SWIFT
  /usr/bin/swiftc -O -framework Speech -framework Foundation "$SPEECH_SRC" -o "$BUNDLE/Contents/MacOS/speech_transcribe" || true
  rm -rf "$(dirname "$SPEECH_SRC")"
fi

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

for sz in [512]:
    write_png(os.path.join(out_dir, "icon_512x512.png"), sz)
PY

sips -s format icns "$ICONSET/icon_512x512.png" --out "$BUNDLE/Contents/Resources/app_icon.icns" >/dev/null 2>&1 || true
rm -rf "$(dirname "$ICONSET")"

cat > "$BUNDLE/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>English</string>
  <key>CFBundleDisplayName</key>
  <string>OpenMeeting</string>
  <key>CFBundleExecutable</key>
  <string>openmeeting</string>
  <key>CFBundleIconFile</key>
  <string>app_icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>ai.openmeeting.app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>OpenMeeting</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>1.11.2</string>
  <key>CFBundleVersion</key>
  <string>1.11.2</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>OpenMeeting requests microphone access when live audio capture is enabled.</string>
  <key>NSAudioCaptureUsageDescription</key>
  <string>OpenMeeting requests system audio capture access when live capture is enabled.</string>
  <key>NSScreenCaptureUsageDescription</key>
  <string>OpenMeeting requests screen recording permission for system audio capture when enabled.</string>
  <key>NSSpeechRecognitionUsageDescription</key>
  <string>OpenMeeting uses on-device macOS Speech Recognition when Apple Speech is selected.</string>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$BUNDLE" >/dev/null 2>&1 || true
echo "Packaged macOS app bundle cleanly at: $BUNDLE"

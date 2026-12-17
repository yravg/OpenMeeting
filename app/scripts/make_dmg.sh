#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="$APP_DIR/dist"
APP_BUNDLE="$DIST_DIR/OpenMeeting.app"

if [[ ! -d "$APP_BUNDLE" ]]; then
  echo "ERROR: Packaged app bundle not found at $APP_BUNDLE. Run 'bash scripts/package_macos_app.sh' first." >&2
  exit 1
fi

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$APP_DIR/Cargo.toml" | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "ERROR: Could not read version from $APP_DIR/Cargo.toml" >&2
  exit 1
fi

VOL_NAME="OpenMeeting"
OUT_DMG="$DIST_DIR/OpenMeeting-${VERSION}-aarch64.dmg"
WORK_DIR="$(mktemp -d)"
STAGE_DIR="$WORK_DIR/stage"
RW_DMG="$WORK_DIR/OpenMeeting-rw.dmg"
MOUNT_DIR=""

cleanup() {
  if [[ -n "$MOUNT_DIR" && -d "$MOUNT_DIR" ]]; then
    hdiutil detach "$MOUNT_DIR" -force >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

mkdir -p "$STAGE_DIR"
cp -R "$APP_BUNDLE" "$STAGE_DIR/OpenMeeting.app"
ln -s /Applications "$STAGE_DIR/Applications"

rm -f "$OUT_DMG"
if hdiutil create \
  -srcfolder "$STAGE_DIR" \
  -volname "$VOL_NAME" \
  -fs HFS+ \
  -format UDRW \
  -ov \
  "$RW_DMG" >/dev/null 2>&1; then
  # Attach writable image and apply readable Finder window layout (best-effort in headless sessions)
  MOUNT_DIR="/Volumes/$VOL_NAME"
  ATTACH_OUT="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG" 2>/dev/null || true)"
  DETECTED_MOUNT="$(printf '%s\n' "$ATTACH_OUT" | awk '/\/Volumes\// { idx=index($0,"/Volumes/"); print substr($0, idx); exit }')"
  if [[ -n "$DETECTED_MOUNT" ]]; then
    MOUNT_DIR="$DETECTED_MOUNT"
    osascript <<OSA >/dev/null 2>&1 || true
tell application "Finder"
  tell disk "$VOL_NAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {200, 120, 800, 500}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 96
    set position of item "OpenMeeting.app" of container window to {170, 185}
    set position of item "Applications" of container window to {430, 185}
    close
    open
    update without registering applications
    delay 1
  end tell
end tell
OSA
    sync
    hdiutil detach "$MOUNT_DIR" >/dev/null 2>&1 || hdiutil detach "$MOUNT_DIR" -force >/dev/null 2>&1 || true
    MOUNT_DIR=""
  fi
else
  # Fallback for headless/sandboxed environments where DiskArbitration is unavailable
  hdiutil makehybrid -hfs -hfs-volume-name "$VOL_NAME" -o "$RW_DMG" "$STAGE_DIR" >/dev/null
fi

hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -o "$OUT_DMG" >/dev/null
hdiutil verify "$OUT_DMG" >/dev/null 2>&1 || true

DMG_BYTES="$(stat -f%z "$OUT_DMG")"
DMG_SHA256="$(shasum -a 256 "$OUT_DMG" | awk '{print $1}')"
echo "Created macOS DMG: $OUT_DMG (${DMG_BYTES} bytes, sha256: ${DMG_SHA256})"

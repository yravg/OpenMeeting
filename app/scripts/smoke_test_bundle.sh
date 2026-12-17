#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BUNDLE_BIN="$APP_DIR/dist/Meetily Pro Rebuild.app/Contents/MacOS/MeetilyProRebuild"

if [[ ! -x "$BUNDLE_BIN" ]]; then
  echo "ERROR: Packaged binary not found at $BUNDLE_BIN" >&2
  exit 1
fi

TMP_DATA="$(mktemp -d)"
trap 'rm -rf "$TMP_DATA"' EXIT

SAMPLE_WAV="$TMP_DATA/smoke_call.wav"
printf 'RIFF0000WAVEfmt ' > "$SAMPLE_WAV"

# 1. Run IPC commands against packaged binary (mode switch, meeting create, export, import)
OUT1="$(MEETNOTE_DATA_DIR="$TMP_DATA" "$BUNDLE_BIN" --ipc-stdio <<EOF
{"id":1,"cmd":"bootstrap","payload":{}}
{"id":2,"cmd":"set_ui_mode","payload":{"mode":"full"}}
{"id":3,"cmd":"create_meeting","payload":{"title":"Packaged Smoke Meeting"}}
{"id":4,"cmd":"export_meeting","payload":{"meeting_id":"mtg-sample-01","format":"md"}}
{"id":5,"cmd":"import_audio_file","payload":{"path":"$SAMPLE_WAV"}}
EOF
)"

# 2. Launch a second packaged process to verify persistence across restart
OUT2="$(MEETNOTE_DATA_DIR="$TMP_DATA" "$BUNDLE_BIN" --ipc-stdio <<'EOF'
{"id":6,"cmd":"bootstrap","payload":{}}
EOF
)"

python3 - "$OUT1" "$OUT2" <<'PY'
import json, os, sys

lines1 = [json.loads(l) for l in sys.argv[1].splitlines() if l.strip()]
lines2 = [json.loads(l) for l in sys.argv[2].splitlines() if l.strip()]
assert len(lines1) == 5, f"Expected 5 IPC responses, got {len(lines1)}"
assert lines1[0]["snapshot"]["data"]["ui_mode"] == "simple"
assert lines1[1]["snapshot"]["data"]["ui_mode"] == "full"
exp_path = lines1[3]["result"]["path"]
assert os.path.isfile(exp_path), f"Exported file missing: {exp_path}"
imp_id = lines1[4]["result"]["meeting_id"]
assert any(m["id"] == imp_id and m["title"] == "smoke_call" for m in lines1[4]["snapshot"]["data"]["meetings"])

boot2 = lines2[0]["snapshot"]["data"]
assert boot2["ui_mode"] == "full", "Mode did not persist across packaged restart"
assert any(m["title"] == "Packaged Smoke Meeting" for m in boot2["meetings"]), "Created meeting did not persist"
print("Packaged .app smoke test PASSED (IPC, persistence, Simple/Full switch, real export, real import).")
PY

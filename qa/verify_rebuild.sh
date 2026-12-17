#!/usr/bin/env bash
# Independent verification for the Meetily Pro rebuild.
# Runs the packaged binary over its IPC channel with REAL audio files and asserts
# that the app produced real, persisted, playable results.
set -uo pipefail

REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="${APP_DIR:-$REPO_DIR/app}"
BUNDLE=""
for candidate in "$APP_DIR/dist/OpenMeeting.app" "$APP_DIR/dist/Meetily Pro Rebuild.app"; do
  [ -d "$candidate" ] && BUNDLE="$candidate" && break
done
if [ -z "$BUNDLE" ]; then
  echo "ERROR: no packaged app under $APP_DIR/dist. Build it first:" >&2
  echo "  cd $APP_DIR && cargo build --release && bash scripts/package_macos_app.sh" >&2
  exit 1
fi
BIN="$BUNDLE/Contents/MacOS/OpenMeeting"
[ -x "$BIN" ] || BIN="$BUNDLE/Contents/MacOS/MeetilyProRebuild"
FIXTURES="${FIXTURES:-$HOME/Library/Application Support/OpenMeeting/fixtures}"
WHISPER_BIN="${WHISPER_BIN:-$HOME/Library/Application Support/OpenMeeting/whisper/whisper-cli}"
MODEL_DIR="${MODEL_DIR:-$HOME/Library/Application Support/OpenMeeting/models}"

PASS=0; FAIL=0
ok()   { printf '  PASS  %s\n' "$1"; PASS=$((PASS+1)); }
bad()  { printf '  FAIL  %s\n' "$1"; FAIL=$((FAIL+1)); }
check(){ if [ "$1" = "0" ]; then ok "$2"; else bad "$2"; fi }

echo "== binaries =="
[ -x "$BIN" ]; check $? "packaged binary exists at $BIN"
[ -x "$WHISPER_BIN" ]; check $? "local whisper.cpp CLI present"
[ -f "$MODEL_DIR/ggml-base.en.bin" ]; check $? "whisper base.en model present"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "== real audio import through the real IPC =="
SPOKEN="$FIXTURES/sp_LDC93S1.wav"
LONG="$FIXTURES/long_music.mp3"
POD="$FIXTURES/podcast_16k.wav"

for f in "$SPOKEN" "$LONG" "$POD"; do
  [ -f "$f" ]; check $? "fixture present: $(basename "$f")"
done

OUT="$(MEETNOTE_DATA_DIR="$TMP" "$BIN" --ipc-stdio <<EOF
{"id":1,"cmd":"import_audio_file","payload":{"path":"$SPOKEN"}}
{"id":2,"cmd":"import_audio_file","payload":{"path":"$LONG"}}
{"id":3,"cmd":"import_audio_file","payload":{"path":"$POD"}}
{"id":4,"cmd":"bootstrap","payload":{}}
EOF
)"

echo "$OUT" > "$TMP/out.jsonl"

python3 - "$TMP/out.jsonl" "$TMP" <<'PY'
import json, os, sys, subprocess
lines=[json.loads(l) for l in open(sys.argv[1]) if l.strip()]
tmp=sys.argv[2]
data=lines[-1].get("snapshot",{}).get("data",{})
meetings={m["title"]: m for m in data.get("meetings",[])}
fails=[]

def want(cond, msg):
    print(("  PASS  " if cond else "  FAIL  ")+msg)
    if not cond: fails.append(msg)

sp=meetings.get("sp_LDC93S1")
want(sp is not None, "imported the real speech file as a meeting")
if sp:
    want(sp.get("duration_seconds") and sp["duration_seconds"]>2.0,
         f"real duration recorded for speech file ({sp.get('duration_seconds')}s)")
    want(sp.get("audio_size_bytes") and sp["audio_size_bytes"]>10000,
         f"real byte size recorded ({sp.get('audio_size_bytes')})")
    want(bool(sp.get("audio_path")), "audio path stored on the meeting")
    p=sp.get("audio_path")
    if p:
        want(os.path.isfile(p), f"audio file exists on disk: {os.path.basename(p)}")
        want(os.path.realpath(p).startswith(os.path.realpath(tmp)) or "Application Support" in p,
             "audio lives in the app data area, not a temporary path")
        if os.path.isfile(p) and p.lower().endswith(".wav"):
            head=open(p,'rb').read(12)
            want(head[:4]==b'RIFF' and head[8:12]==b'WAVE', "stored audio is a valid WAV container")

lg=meetings.get("long_music")
want(lg is not None, "imported the real 5m48s audio file")
if lg:
    d=lg.get("duration_seconds") or 0
    want(abs(d-348.06)<1.0, f"long file duration probed accurately ({d:.2f}s vs 348.06s)")

want(any(len(m.get("segments",[]))>0 for m in meetings.values()),
     "at least one imported file produced real transcript segments")
for m in meetings.values():
    segs=m.get("segments",[])
    if segs:
        ts=[s.get("audio_start_time",0) for s in segs]
        want(ts==sorted(ts), f"segment timestamps increase for {m['title']}")
        break

# exported artifact check
print(json.dumps({"fails":len(fails)}))
sys.exit(1 if fails else 0)
PY
[ $? -eq 0 ]; check $? "real-audio import assertions"

echo "== local transcription backend (whisper.cpp) =="
if [ -x "$WHISPER_BIN" ] && [ -f "$MODEL_DIR/ggml-base.en.bin" ] && [ -f "$SPOKEN" ]; then
  "$WHISPER_BIN" -m "$MODEL_DIR/ggml-base.en.bin" -f "$SPOKEN" -l en -nt >"$TMP/asr.txt" 2>/dev/null
  grep -qiE "[a-z]{3,}" "$TMP/asr.txt"; check $? "whisper.cpp produced real English text from the real speech file"
  tr -d '\n' < "$TMP/asr.txt" | tail -c 120 | sed 's/^/        /'
  echo
else
  echo "  SKIP  whisper.cpp backend not available"
fi

echo "== feature parity markers in the shipped UI =="
HTML="$APP_DIR/web/index.html"
if [ -f "$HTML" ]; then
  for marker in "player" "play" "seek" "speed" "meter" "Filter" "confidence" "Verified" "Rename" "Re-transcribe" "Copy Transcript" "Export" "prompt" "pill" "Import"; do
    grep -qi -- "$marker" "$HTML"; check $? "UI still contains: $marker"
  done
else
  bad "web/index.html missing"
fi

echo
printf 'RESULT: %d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]

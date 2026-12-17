#!/usr/bin/env python3
"""Independent end-to-end verification of the Meetily Pro rebuild.

Drives the packaged binary over its real IPC channel with real audio and real
models, then checks that what came back is genuine.
"""
import json
import os
import subprocess
import sys
import tempfile

REPO_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
APP_DIR = os.environ.get("APP_DIR", os.path.join(REPO_DIR, "app"))
FIX = os.environ.get(
    "FIXTURES", os.path.expanduser("~/Library/Application Support/OpenMeeting/fixtures")
)
SPEECH = os.path.join(FIX, "sp_LDC93S1.wav")

BUNDLE = ""
for candidate in ("OpenMeeting.app", "Meetily Pro Rebuild.app"):
    path = os.path.join(APP_DIR, "dist", candidate)
    if os.path.isdir(path):
        BUNDLE = path
        break
if not BUNDLE:
    raise SystemExit(
        f"no packaged app under {os.path.join(APP_DIR, 'dist')}. "
        f"Build it first: cd {APP_DIR} && cargo build --release && bash scripts/package_macos_app.sh"
    )
BIN = os.path.join(BUNDLE, "Contents/MacOS/OpenMeeting")
if not os.access(BIN, os.X_OK):
    BIN = os.path.join(BUNDLE, "Contents/MacOS/MeetilyProRebuild")

results = []


def check(cond, msg, detail=""):
    results.append((bool(cond), msg, detail))
    print(("  PASS  " if cond else "  FAIL  ") + msg + (f"  [{detail}]" if detail else ""))


def run(tmp, cmds):
    env = dict(os.environ, MEETNOTE_DATA_DIR=tmp)
    payload = "\n".join(json.dumps(c) for c in cmds)
    p = subprocess.run(
        [BIN, "--ipc-stdio"], input=payload, capture_output=True, text=True, env=env
    )
    out = []
    for line in p.stdout.splitlines():
        line = line.strip()
        if line.startswith("{"):
            out.append(json.loads(line))
    return out


def main():
    tmp = tempfile.mkdtemp()
    check(os.access(BIN, os.X_OK), "packaged binary is executable", BIN)

    # 1. import the real speech file
    res = run(tmp, [
        {"id": 1, "cmd": "import_audio_file", "payload": {"path": SPEECH}},
        {"id": 2, "cmd": "bootstrap", "payload": {}},
    ])
    check(bool(res), "app answered over the real IPC channel")
    mid = (res[0].get("result") or {}).get("meeting_id")
    check(bool(mid), "real speech file imported", mid or "")

    data = res[-1]["snapshot"]["data"]
    m = next((x for x in data["meetings"] if x["id"] == mid), {})
    check("Whisper" in (m.get("engine_used") or ""), "transcribed by local Whisper",
          m.get("engine_used") or "")
    segs = m.get("segments") or []
    check(len(segs) > 0, "transcript has real segments", f"{len(segs)} segment(s)")
    text = " ".join(s.get("text", "") for s in segs).lower()
    check("wash water" in text, "transcript contains the real spoken words",
          " ".join(s.get("text", "") for s in segs)[:70])
    check(all(
        s.get("audio_end_time", 0) <= (m.get("duration_seconds") or 0) + 0.1 for s in segs
    ), "segment timestamps stay inside the real file duration")
    check(all((s.get("speaker_name") or "") != "" for s in segs),
          "every segment carries a speaker label (Unattributed when unknown)")

    # 2. generate a summary with the local model
    res2 = run(tmp, [
        {"id": 1, "cmd": "generate_summary", "payload": {"meeting_id": mid}},
        {"id": 2, "cmd": "bootstrap", "payload": {}},
    ])
    data2 = res2[-1]["snapshot"]["data"]
    m2 = next((x for x in data2["meetings"] if x["id"] == mid), {})
    sm = m2.get("summary") or {}
    check(sm.get("is_deterministic_local") is False, "summary came from a model, not the template",
          sm.get("generation_source") or "")
    check("llama" in (sm.get("generation_source") or "").lower()
          or "Local LLM" in (sm.get("generation_source") or ""),
          "summary labelled Local LLM", sm.get("generation_source") or "")
    md = sm.get("markdown") or ""
    check(len(md) > 60, "summary markdown is not empty", f"{len(md)} chars")
    check("## " in md, "summary follows the template sections")
    check("- Instruction:" not in md and "- Format:" not in md,
          "summary contains no echoed prompt instructions")

    # 3. exports in every format
    for fmt, magic in (("md", None), ("json", b"{"), ("txt", None), ("pdf", b"%PDF"),
                        ("docx", b"PK")):
        r = run(tmp, [{"id": 1, "cmd": "export_meeting",
                       "payload": {"meeting_id": mid, "format": fmt}}])
        path = ((r[-1].get("result") or {}).get("path")) if r else None
        if not path:
            path = (r[-1].get("snapshot") or {}).get("last_export_path")
        ok = bool(path) and os.path.isfile(path)
        check(ok, f"{fmt.upper()} export written to disk", path or "")
        if ok and magic:
            head = open(path, "rb").read(4)
            check(head.startswith(magic), f"{fmt.upper()} export has the correct file signature",
                  repr(head))

    # 4. device enumeration must be real, not the old placeholders
    r = run(tmp, [{"id": 1, "cmd": "bootstrap", "payload": {}}])
    cap = (r[-1]["snapshot"] or {}).get("capture") or {}
    mics = cap.get("mic_devices") or []
    check(len(mics) > 0, "microphone devices enumerated", ", ".join(mics[:3]))
    check("System Default Microphone" not in mics or len(mics) > 1,
          "device list is not just the old placeholder")

    # 5. meeting detection must report real state
    r = run(tmp, [{"id": 1, "cmd": "poll_meeting_detection", "payload": {}}])
    check(bool(r), "meeting detection poll answered")
    snap = (r[-1].get("snapshot") or {})
    det = snap.get("detection") or (snap.get("data") or {}).get("detection") or {}
    check(det != {}, "detection state is exposed", json.dumps(det)[:90])

    failed = [r for r in results if not r[0]]
    print()
    print(f"RESULT: {len(results) - len(failed)} passed, {len(failed)} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

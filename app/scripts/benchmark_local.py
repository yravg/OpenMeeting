"""Run local speech-to-summary checks in disposable state on macOS. Requires say and ffmpeg."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

CASES = [
    ("shipping", "Today we reviewed the shipping plan for the new equipment. We decided to use the north port because the south port is closed for repairs.",
     "Sarah will send the updated shipping plan by Friday. The next meeting will be on Tuesday to review the final delivery schedule.",
     ["north", "port", "sarah", "friday"]),
    ("podcast", "Welcome to our gardening podcast. Today we discuss growing tomatoes in small gardens. Tomatoes need plenty of sunlight and regular watering.",
     "Our guest recommends planting tomatoes in early spring. Use compost to improve the soil and water the plants in the morning.",
     ["tomatoes", "spring", "compost"]),
    ("inspection", "This is the weekly inspection meeting. The team inspected the bridge on Monday. We decided to postpone the repair until June because of heavy rain.",
     "David will send the inspection report by Wednesday. The bridge will stay closed until the safety checks are complete.",
     ["june", "david", "wednesday", "bridge"]),
]


def synthesize(root, name, first, second):
    tracks = []
    for voice, text in [("Samantha", first), ("Daniel", second)]:
        path = root / (voice + ".aiff")
        subprocess.run(["say", "-v", voice, "-r", "145", "-o", path, text], check=True)
        tracks.extend(["-i", path])
    path = root / (name + ".wav")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *tracks, "-filter_complex",
                    "[0:a][1:a]concat=n=2:v=0:a=1", "-ar", "16000", "-ac", "1", path], check=True)
    return path



def long_case(root):
    """22:08 of sparse speech. Check the first, middle and final audio windows."""
    import wave

    cues = [
        (0, "We decided to use the north port for all shipments. Sarah will send the shipping plan by Friday.", "sarah", "friday"),
        (665, "We reviewed the bridge inspection. David will send the inspection report by Wednesday.", "david", "wednesday"),
        (1319, "We approved the new budget. Emma will send the budget to the team by Monday.", "emma", "monday"),
    ]
    wav = root / "timed.wav"
    voice = root / "voice.aiff"
    with wave.open(str(wav), "wb") as output:
        output.setparams((1, 2, 16000, 0, "NONE", "NONE"))
        for at, line, _, _ in cues:
            subprocess.run(["say", "-v", "Samantha", "-r", "152", "-o", voice, line], check=True)
            pcm = subprocess.check_output(["ffmpeg", "-v", "error", "-i", voice, "-ac", "1", "-ar", "16000", "-f", "s16le", "-"])
            output.writeframes(bytes((at * 16000 - output.tell()) * 2))
            output.writeframes(pcm)
        output.writeframes(bytes((1328 * 16000 - output.tell()) * 2))
    return wav, cues


def run(binary, model, tmp, timed=False):
    proc = subprocess.Popen([binary.resolve(), "--ipc-stdio"], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True, env=dict(os.environ, MEETNOTE_DATA_DIR=str(tmp)))

    def call(cmd, **payload):
        print(json.dumps(dict(id=1, cmd=cmd, payload=payload)), file=proc.stdin, flush=True)
        result = json.loads(proc.stdout.readline())
        if not result["ok"]:
            raise RuntimeError(result["error"])
        return result["snapshot"]["data"]["meetings"][0]

    failed = False
    try:
        call("update_transcription", provider="Local Whisper", model=model)
        call("update_summary_config", provider="Built-in AI", model="Qwen2.5-1.5B-Instruct-Q4_K_M.gguf")
        if timed:
            wav, cues = long_case(tmp)
            meeting = call("import_audio_file", path=str(wav))
            summary = call("generate_summary", meeting_id=meeting["id"], template_id="standard_meeting")["summary"]
            failed |= abs(meeting["duration_seconds"] - 1328) > 0.1 or summary["is_deterministic_local"]
            for at, _, owner, due in cues:
                heard = any(abs(s["audio_start_time"] - at) < 10 and owner in s["text"].lower() for s in meeting["segments"])
                assigned = any(owner in row and due in row and row.startswith("|") for row in summary["markdown"].lower().splitlines())
                print(at, owner, due, "transcript", heard, "action", assigned, flush=True)
                failed |= not (heard and assigned)
            return int(failed)
        for name, first, second, facts in CASES:
            path = synthesize(tmp, name, first, second)
            start = time.monotonic()
            meeting = call("import_audio_file", path=str(path))
            speech = " ".join(s["text"] for s in meeting["segments"])
            transcribed = time.monotonic()
            print(name, round(meeting["duration_seconds"], 2), round(transcribed-start, 2), speech, flush=True)
            saved = call("generate_summary", meeting_id=meeting["id"], template_id="standard_meeting")
            summary = saved["summary"]
            if not summary or summary["is_deterministic_local"] or not summary["markdown"].strip():
                raise RuntimeError("Missing local model output for " + name)
            print(summary["model"], round(time.monotonic()-transcribed, 2), summary["markdown"], flush=True)
            actions=summary["markdown"].split("## Action Items")[-1].split("## ")[0].lower()
            if name == "podcast":
                failed |= any(line.startswith("| ") and not line.startswith(("| **", "| ---", "| —")) for line in actions.splitlines())
            else:
                owner, due = ("sarah", "friday") if name == "shipping" else ("david", "wednesday")
                failed |= not any(owner in line and due in line for line in actions.splitlines())
            for stage, text in [("transcript", speech), ("summary", summary["markdown"])]:
                missing = [fact for fact in facts if not re.search(r"\b"+fact+r"\b", text.lower())]
                print(name, stage, "missing", missing, flush=True)
                failed |= bool(missing)
    finally:
        proc.stdin.close()
        proc.wait(timeout=15)
    return int(failed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--model", default="ggml-base.en.bin")
    parser.add_argument("--timed", action="store_true", help="Run a 22:08 sparse audio test instead of short clips")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        raise SystemExit(run(args.binary, args.model, Path(directory), args.timed))

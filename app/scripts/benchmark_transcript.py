"""Check a dense synthetic transcript against the local summary model in disposable state."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

UPDATES = [
    "We reviewed the current programme and available manpower for vessel number {} at the north terminal.",
    "The crew reviewed the daily lifting inspection results for equipment group {} and updated the register.",
    "The weekly forecast includes the latest expected delivery of the new pipe supports for shipment number {}.",
    "There are still pending checks covering electrical wiring and water supply at the north entrance of warehouse {}.",
    "Project management reviewed completion of the pressure tests and outstanding work for section {} of the pipeline.",
]
CUES = {
    0: ("We decided to use the north port.", "Sarah", "send the shipping plan", "Friday"),
    73: ("We approved the bridge inspection.", "David", "send the inspection report", "Wednesday"),
    149: ("We agreed to close the budget review.", "Emma", "send the budget", "Monday"),
}


def run(binary, root):
    def call(cmd, **payload):
        request = dict(id=1, cmd=cmd, payload=payload)
        proc = subprocess.run(
            [binary, "--ipc-stdio"], input=json.dumps(request) + "\n",
            capture_output=True, env=dict(os.environ, MEETNOTE_DATA_DIR=str(root)),
            text=True, check=True, timeout=600,
        )
        result = json.loads(proc.stdout.splitlines()[0])
        if not result["ok"]:
            raise RuntimeError(result.get("error"))
        return result["snapshot"]["data"]

    data = call("bootstrap")
    meeting = data["meetings"][0]
    template = meeting["segments"][0]
    meeting.update(title="Port work review", duration_seconds=1328, audio_path=None, summary=None, segments=[])
    expected = []
    for i in range(150):
        start = 8.8 * i
        timestamp = f"{int(start // 60):02}:{int(start % 60):02}"
        text = UPDATES[i % len(UPDATES)].format(i)
        if i in CUES:
            decision, owner, task, due = CUES[i]
            text = f"{decision} {owner} will {task} by {due}."
            expected.append((decision, owner, task, due, timestamp))
        meeting["segments"].append(dict(template, text=text, id=i + 1, audio_start_time=start,
                                        audio_end_time=start + 8, timestamp=timestamp))
    data["summary"].update(provider="Built-in AI", model="Qwen2.5-1.5B-Instruct-Q4_K_M.gguf")
    (root / "state.json").write_text(json.dumps(data))
    result = call("generate_summary", meeting_id=meeting["id"], template_id="standard_meeting")
    summary = result["meetings"][0]["summary"]
    if summary["is_deterministic_local"]:
        raise RuntimeError("Expected model generation")
    markdown = summary["markdown"]
    for decision, owner, task, due, timestamp in expected:
        rows = [line for line in markdown.splitlines() if line.startswith("| " + owner + " |")]
        imperative = decision.removeprefix("We decided to ").removeprefix("We agreed to ")
        supported = any(line.lower() in ("- " + decision.lower(), "- " + imperative.lower())
                        for line in markdown.splitlines())
        if not supported or len(rows) != 1 or not all(s in rows[0] for s in (task, due, timestamp)):
            raise RuntimeError(f"Check {owner} at {timestamp}: {rows}")
        print(timestamp, owner, due, "passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        run(sys.argv[1], Path(directory))

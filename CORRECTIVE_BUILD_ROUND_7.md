# Meetily Pro corrective build round 7: summary quality, real exports, real detection, real pill

Rounds 1 to 6 delivered the reference UI, the restored MeetNote Pro feature set, real microphone capture, real
playback, real local Whisper transcription and a real local LLM summary path. Round 7 improves the summary
quality with evidence gathered on this machine and closes the remaining simulated Pro behaviours.

## 1. Local summary quality (verified on this machine)

Measured with the installed CPU runtime and real transcripts:

- `Qwen2.5-0.5B-Instruct-Q4_K_M.gguf` (379 MB) produces usable but shallow summaries and ignores the required
  action-item table.
- `Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` (940 MB) is installed at
  `~/Library/Application Support/MeetilyProRebuild/models/Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` and produces a
  correct four-section summary including a real Markdown table with transcript timestamps, at roughly
  118 tokens per second on CPU.
- Make the 1.5B model the default local model when it is present, keep 0.5B selectable, and make the model
  list show the real sizes.

Prompt shape that works (verified output: four headings, real bullets, real table):

```
Write the meeting summary now. Output the Markdown body only, starting with the first heading.
Never output explanations, preambles, or the instructions themselves.

Use these headings exactly once each, in this order:
## Summary
(one paragraph)
## Key Decisions
(a bullet list)
## Action Items
(a Markdown table whose header row is exactly: | Owner | Task | Due | Reference Transcript Segment | Segment Time stamp |
and whose rows use a real timestamp from the transcript in the last column)
## Discussion Highlights
(a bullet list)

Meeting: <title>
Transcript:
[<timestamp>] <speaker>: <text>
```

- Build the prompt in this shape: a strict skeleton with no `- Instruction:` or `- Format:` lines, because
  small models echo those lines as content.
- Parser rules:
  - only `## ` (level 2) starts a new section; `###` lines stay inside the current section as body text
  - content before the first level-2 heading is preamble and must be discarded
  - drop echoed instruction lines (lines that begin with `- Instruction:`, `- Format:`, or that repeat the
    heading list) from section bodies
  - if an Action Items row does not carry a real transcript timestamp in its last column, substitute the
    timestamp of the segment it refers to, so the table always carries real timestamps
- A summary produced by the model keeps the `Local LLM` label and the model name; the deterministic template
  summary keeps its own label. Never mix them.

## 2. Real export formats

- Add **PDF** and **DOCX** next to the existing Markdown, JSON and TXT.
- PDF: write the summary as text and pipe it through the built-in `/usr/sbin/cupsfilter <input> > <out.pdf>`.
  Verified on this machine: it produces a valid `PDF document, version 1.3`.
- DOCX: use the built-in `/usr/bin/textutil -convert docx -output <out.docx> <in.txt>`. Verified: a valid
  3.5 KB `.docx` is produced.
- Every export reports the real written path and real byte size, and the file must exist on disk.
- Keep Markdown, JSON and TXT unchanged.

## 3. Real automatic meeting detection

- Poll the running applications through `NSWorkspace.sharedWorkspace().runningApplications` and use each
  application `bundleIdentifier` to detect a foreground meeting application, ignoring the nine default ignored
  bundle ids already in `mechanics.json` (`com.obsproject.obs-studio`, `so.cap.desktop`,
  `com.apple.QuickTimePlayerX`, `com.telestream.screenflow9`, `com.techsmith.camtasia2021`,
  `com.reincubate.camostudio`, `com.ecamm.EcammLive`, `com.loom.desktop`, `us.zoom.ringcentral`).
- Honor the existing settings exactly: check interval 5 s, auto-record start delay 15 s clamped to 3..300 s,
  auto-record end delay 60 s clamped to 10..300 s, the enable switches and the notification switch.
- An auto-started recording must use the real microphone capture path, write a real WAV, and create and
  persist the meeting like a manual recording.
- Show the real detection state in the UI: the meeting apps currently detected, the last detection time and
  the number of auto-started recordings. If detection cannot run, say so plainly.

## 4. Real floating pill window

- Implement the floating recording pill as a real always-on-top `NSPanel` that can be dragged, shows the
  recording state and offers Stop. Create it only when the Floating Recording Pill switch is on, never steal
  focus, and close it cleanly on quit.
- Keep the in-app pill and apply the persisted anchor (`top` / `center` by default from `mechanics.json`) to
  the real window.

## 5. Real audio device enumeration

- Replace the hardcoded microphone and system-audio device lists with the real devices reported by `cpal`,
  including sample rate and channel count where available.
- The selected device must be the one the capture path opens, and the UI must show which device is active.
- If a device cannot be opened, report the real error.

## Verification

- Rust tests:
  - the PDF export starts with the PDF magic bytes and is non-empty; the DOCX export starts with `PK`
  - meeting detection classifies bundle ids correctly, honours the ignored list, and computes the clamped
    start and end delays
  - the summary parser ignores preamble, keeps `###` content inside its section, drops echoed instruction
    lines, and substitutes a real timestamp into an Action Items row that lacks one
  - device enumeration returns the real device names on this machine and not the old placeholder list
  - an end-to-end test that runs the real llama-cli with the real 1.5B model over a real transcript asserts a
    summary with a real action-item table containing a real transcript timestamp
- DOM test: the export menu offers PDF and DOCX, the detection panel shows the real state, the model selector
  lists the installed models.
- Run and report:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/dom.test.mjs
cargo build --release
bash scripts/package_macos_app.sh
bash scripts/smoke_test_bundle.sh
```

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app`, then run the real end-to-end check
  with `~/Library/Application Support/MeetilyProRebuild/fixtures/sp_LDC93S1.wav` and capture screenshots of the
  export menu, the detection panel and a meeting with a local-model summary.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

# Meetily Pro corrective build round 2

Round 1 is a good functional baseline: real IPC, atomic Application Support persistence, Simple/Full mode, five-tab Simple settings, real import/export/clipboard, template-driven deterministic summaries, seven Rust tests, and the DOM/IPC test all pass.

Finish the remaining reference-fidelity and delivery issues below.

## 1. Reference fidelity in Simple mode

Compare directly against the installed reference app at `/Users/ricodmarlon/Applications/Meetily Pro.app` and the user's reference screenshots. Do not overwrite it.

- Match the visible application name/title in Simple mode to `Meetily Pro` rather than `MeetNote`. Keep a clear About note that this is an independent recreation, not the signed vendor build.
- The persistent bottom-right status control currently reads `Notes Mode (Cmd+Shift+R) / New Note`. In the reference it is a recording status control reading `Ready (Cmd+Shift+R) / Record`, with recording/stop states. Change it to the reference behavior and wording. Because live capture is not linked, the Record action must start an explicitly labeled notes-only session or show the truthful unsupported notice; it must not pretend audio was captured.
- Use true switch controls for Recording Automation, Floating Pill, Save Audio, and Recording Start Notification. They must not render as empty checkbox squares.
- Keep the exact Simple five Settings tabs and the reference labels.
- Make the Simple meeting layout closer to the reference: summary title/date at the top, AI Summary / Transcript tabs at the upper-right of the content header, and the summary action controls in the reference position and order. Preserve all working actions.
- Ensure About is reachable and visibly identifies the recreation, version 1.11.2, and truthful capability status.

## 2. Packaged app

- Produce a separate macOS `.app` bundle under `dist/`, for example `dist/Meetily Pro Rebuild.app`.
- Include `Info.plist`, executable, icon if available, microphone usage description, and a version matching 1.11.2.
- Do not install over `/Users/ricodmarlon/Applications/Meetily Pro.app`.
- Verify the packaged bundle launches and can perform IPC, persistence, Simple/Full switching, export and import. Add a script/command that rebuilds the package deterministically.

## 3. Extend verification

- Keep all existing Rust and DOM/IPC tests passing.
- Add DOM assertions for the corrected status-control wording, switch controls, and visible `Meetily Pro` Simple title.
- Add a packaged-app launch smoke test or script.
- Re-run:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/dom.test.mjs
cargo build --release
```

- Capture a fresh Simple home, Simple Settings/General, Full home, and Full Advanced screenshot from the packaged app.

Do not claim the live microphone/system-audio, ONNX diarization, local GGUF inference, or cloud AI engines are implemented until their backends and models are actually linked. The current truthful unsupported notice is correct and must remain.

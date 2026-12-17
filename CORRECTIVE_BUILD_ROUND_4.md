# Meetily Pro corrective build round 4: feature restoration and real audio

Rounds 1 to 3 produced a truthful, persistent app with Simple/Full modes and a five-tab reference Settings UI.
This round restores everything the original MeetNote Pro recreation had, and turns the audio path into a real one.

**Hard rule: do not remove any existing feature.** Every capability of the original MeetNote Pro recreation and
everything added in rounds 1-3 must still exist and still work after this round. Simple mode keeps the reference
Meetily Pro v1.11.2 appearance; Full mode keeps the richer MeetNote Pro feature set. Nothing is dropped to make
either mode simpler.

## 1. Restore the original MeetNote Pro feature set

Audit the original feature list and make sure every item exists again, is wired to real data, and is covered by a
test:

- **Audio player bar** under the transcript: play/pause, seek slider, speed control (1x / 1.5x / 2x), current
  time and duration. It must play the **real audio file** of the selected meeting, and seeking must move the real
  audio position.
- **Live level meters (VU)**: real amplitude values computed from the actual audio, not hardcoded widths. Update
  while playing and while recording.
- **Speaker filter chips** (All, Host, each speaker) plus the per-meeting line filter, both wired to the real
  segment list.
- **Per-segment confidence and "Verified" badge**, plus the inline Edit control for transcript text and speaker
  reassignment, including "apply to all segments of this speaker".
- **Meeting title rename inside the meeting workspace**, not only from the sidebar.
- **Custom prompt field** in the meeting view, passed into summary generation.
- **Re-transcribe** action on the meeting, preserving hand-edited speaker labels.
- **Import flow with visible progress, cancel and retry**, using the native file picker and then a real job.
- **Export** in MD, JSON and TXT, plus Copy Transcript and Copy Summary.
- **Floating pill**, **status toast**, **job banner**, **About dialog**, **dark mode**, **collapsible sidebar**,
  **global search**, **meeting delete and rename from the sidebar**.

Write a feature-parity checklist file in the repo (for example `app/FEATURE_PARITY.md`) listing each item with the
file and line that implements it, and add an automated test that fails if a named feature is missing from the
rendered UI.

## 2. Real audio playback

- Serve the recordings directory to the webview from a local HTTP server bound to `127.0.0.1` on an ephemeral
  port, so the UI can use a real `<audio>` element and the Web Audio API. Only bind to loopback.
- The player must support play, pause, seek, speed change, and reporting the current position to the transcript
  so a transcript line can be clicked to seek the audio to that timestamp.
- Compute real duration, sample rate, channels and bit depth for imported files, and show them in the UI.

## 3. Real microphone capture

- Capture the microphone natively in Rust with `cpal` (16 kHz mono target, resample if needed) and write a real
  WAV file into the recordings directory. The saved file must be a valid, playable WAV.
- Stream real level values to the UI while capturing, and drive the VU meters from them.
- Stopping must finalize the WAV, set the real duration on the meeting, and make the file playable in the
  audio bar immediately.
- If the OS denies microphone access, report the real error and the exact permission the user must grant in
  System Settings. Never simulate a recording.
- Add the required usage descriptions to the packaged `Info.plist`.

## 4. Real transcription of a real file

- Implement transcription with the macOS Speech framework (`SFSpeechRecognizer` +
  `SFSpeechURLRecognitionRequest`) over the imported or recorded file, preferring on-device recognition when
  available, and chunking long audio so a full podcast episode is transcribed.
- Add `NSSpeechRecognitionUsageDescription` to the packaged `Info.plist`.
- If recognition is unavailable, permission is denied, or the language is unsupported, say exactly that and offer
  the truthful fallback. Do not present template or placeholder text as a transcript.
- Segment the transcript by real speech energy using the extracted audio, so segments carry real start and end
  timestamps instead of fixed blocks. Keep the 300 ms pre-roll and 400 ms redemption values from
  `mechanics.json`.
- Speaker attribution: when diarization is not available, label segments by channel or by an explicit
  "Unattributed" label and state the limitation in the UI. Do not invent speaker names.

## 5. Real audio import and container probing

- Use `ffmpeg` when available (fall back to `afinfo`) to probe duration, codec, channels and sample rate for
  mp3, m4a, wav, flac, aiff, mp4, mov, mkv and webm.
- Copy or reference the imported file so it is playable in the app, and store the real file name, byte size,
  modified time and probed metadata on the meeting.

## 6. Restore the remaining Pro behaviours that are still simulated

- **Real notifications**: post macOS notifications for recording started and stopped using the notification
  system, honoring the Notifications switches in Settings.
- **Real gateway**: run a loopback HTTP API on port 9876 (configurable) implementing the documented endpoints,
  scoped API keys, pairing, webhook delivery and a persisted audit log. It must be off by default and only bind
  to `127.0.0.1` unless the user explicitly enables LAN binding.
- **Global shortcut**: register `Cmd+Shift+R` (configurable) to start and stop a recording, and show the real
  registered status in Settings.
- **Floating pill**: keep the in-app pill; make it a real always-on-top window if that is achievable without
  destabilising the build, otherwise state clearly that it is in-app only.
- **Meeting detection**: keep the configuration honest. If detection is not running, say so instead of showing a
  switch that does nothing.

## 7. Verification

- Extend the Rust test suite: WAV writer output is valid and has the expected header, duration probe works on a
  generated file, energy segmentation produces increasing timestamps, API key scoping and audit logging work,
  notification toggles are honored, and the shortcut registration path returns a real status.
- Extend the DOM test: every feature in the parity checklist renders, the player controls exist and are wired,
  the speaker filter and line filter work, the rename field works, the custom prompt reaches summary generation,
  and Simple mode still hides only the reference-hidden items while keeping the shared features.
- Add an end-to-end test that imports a **real generated audio file** (create one in the test with `say` or by
  writing PCM WAV), probes it, and asserts a real non-zero duration and a playable file path.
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

- Reinstall the bundle to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app` and capture fresh screenshots
  of Simple home, Simple meeting with the player, Full meeting with all restored features, Settings, and the
  transcript view.

## Ground rules

- Do not claim a feature works unless it is implemented and covered by a test.
- Keep the truthful capability notices for anything that is still not linked.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`; it is the reference.

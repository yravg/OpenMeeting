# Meetily Pro corrective build round 5: real local transcription

Round 4 adds the restored MeetNote Pro feature set, real playback, real microphone capture and the Pro
surfaces. This round wires the **verified local Whisper backend** so transcripts are real speech text with
real timestamps, and then proves the whole path with real audio files.

## Verified facts about this machine

- Apple's Speech framework cannot serve as the default here: `Speech.framework` logs
  `No Assistant asset for language en-US`, so `supportsOnDeviceRecognition` is false, and
  `SFSpeechRecognizer.authorizationStatus()` is denied for an unsigned CLI build. The only Apple fallback
  would be server-backed, which conflicts with this app being local-first. Keep the Apple path as an
  **optional** backend only, clearly labelled that it may send audio to Apple when no on-device asset exists.
- A working local runtime is installed and verified:
  - CLI: `~/Library/Application Support/MeetilyProRebuild/whisper/whisper-cli`
    (with `libwhisper.1.9.6.dylib`, `libggml*.dylib` next to it in the same folder)
  - Models: `~/Library/Application Support/MeetilyProRebuild/models/ggml-tiny.en.bin` (74 MB) and
    `ggml-base.en.bin` (141 MB)
  - Use the CPU build. The Metal build aborts here with `failed to allocate Metal buffer`.
- Verified invocation and output shape:

  ```
  whisper-cli -m MODEL -f INPUT_16KHZ_MONO.wav -l en -ojf OUT.json -nt
  ```

  The JSON contains a `transcription` array; each entry has `text` and `timestamps.from` / `timestamps.to`
  formatted as `00:00:00,000`. Those are the transcript segments with real start and end times.
- Verified real transcript of the real speech fixture
  `~/Library/Application Support/MeetilyProRebuild/fixtures/sp_LDC93S1.wav`:
  `She had your dog suit in greasy wash water all year.`
- Real fixtures for tests, all under `~/Library/Application Support/MeetilyProRebuild/fixtures/`:
  - `sp_LDC93S1.wav` - 2.92 s clean English speech
  - `podcast_16k.wav` - 16.17 s of real spoken phrases, 16 kHz mono
  - `long_music.mp3` - 348.06 s real audio

## What to build

1. **Local Whisper transcription provider** (default for local transcription):
   - Settings > Transcription: provider `Local Whisper`, a model selector listing the installed ggml models
     with real readiness checks against the files on disk, a configurable whisper binary path and model
     directory, and a **Download Model** action for the ggml models with real download progress and a real
     file verification (size and Whisper magic header) after the download.
   - Transcribing a meeting converts the audio to 16 kHz mono with ffmpeg (fall back to the original file if
     conversion is not possible), calls the whisper CLI, parses the JSON, and stores the result as real
     transcript segments with real `audio_start_time` / `audio_end_time` and the segment text.
   - Long audio must work: chunk it so a multi-minute file is transcribed fully, not only the first 30 seconds.
   - Progress, cancel and error reporting must be real: surface the whisper process output and its exit code.
   - If the binary or model is missing, say exactly which one is missing and how to fix it. Never emit
     placeholder or template text as if it were a transcription.
2. **Diarization honesty**: when speaker separation is not available, label segments `Unattributed` and say so
   in the UI. When the channel mode is used, label by channel. Do not invent speaker names.
3. **Speaker profiles from real audio**: allow renaming a segment's speaker to an existing profile or creating
   one, keeping `apply to all segments of this speaker`, and preserve hand-edited labels across
   re-transcription.
4. **Summary from a real transcript**: the summary must be built from the real transcript text and the selected
   template, and must be labelled `Deterministic Local Summary` only when no model produced it.

## Verification

- Rust tests:
  - the whisper JSON parser maps `timestamps.from` / `timestamps.to` to segment start and end correctly
  - a chunking function splits a 348 s file into chunks that cover the whole file with no gap
  - the provider reports `missing binary` and `missing model` distinctly, and `ready` when both exist
- End-to-end test using the real fixtures: import `sp_LDC93S1.wav`, transcribe it with the local whisper
  backend, and assert that the stored transcript contains the real sentence text and that the segment
  timestamps are inside the file duration.
- DOM test: the player, the restored feature set and the transcription provider states render and are wired.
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

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app` and capture a screenshot of a meeting
  with a real transcript and the player running.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

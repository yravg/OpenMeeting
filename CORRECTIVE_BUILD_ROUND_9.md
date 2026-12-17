# Meetily Pro corrective build round 9: truthfulness and durability polish

Rounds 1 to 8 delivered the reference UI, the restored MeetNote Pro feature set, real microphone capture, real
playback, real local Whisper transcription, real local LLM summaries, real exports, real meeting detection, a
real floating pill and real local speaker diarization. This round fixes two defects found in independent
verification plus a stale label.

## 1. The transcript note must not contradict itself

Verified on this machine with the real two-speaker fixture: the stored note reads

```
Transcribed locally with whisper-cli (ggml-base.en.bin, 1 chunk(s)). Speaker diarization unavailable;
segments labeled Unattributed. • WeSpeaker ResNet34 ONNX diarized 8 segment(s) into 2 speaker(s)
(threshold 0.75)
```

The first clause comes from the transcription step, which does not know whether diarization will run later, so
the note claims diarization is unavailable and then says it worked.

- Compose the note once, after all steps have run, from the real outcome of each step.
- The note must state the real engine, the real chunk count, and either the real diarization result
  (model, segment count, speaker count, threshold) or the real reason diarization did not run.
- It must never contain a clause that contradicts another clause.
- The same rule applies to the recording path and the re-transcription path.

## 2. Background work must not be lost when the app quits

An import that is still running when the process exits loses its result: after the import command is
acknowledged, a fresh process found only 1 segment with `Unattributed`, while the file written moments later
had 8 diarized segments. The work is real but it can be dropped.

- When the app is asked to quit while an import, re-transcription or summary job is still running, finish the
  job first, persist its result, and only then exit. Do not silently discard completed work.
- Persist the job result to disk before the job is reported as finished, so a crash after the report cannot
  lose it.
- Add a test that starts an import of the real fixture, immediately asks for shutdown, and asserts the
  persisted state afterwards contains the finished segments.

## 3. Stale UI copy

- The PRO settings panel still lists `Base Features: Local Notes • Templates • Markdown/JSON/TXT Export`.
  The app now also exports PDF and DOCX, so the list must reflect the real export formats.
- Check the rest of the UI for copy that no longer matches the real behaviour, for example anything that
  still says a format or a backend is unavailable when it is now available.

## 4. Verification

- Rust tests:
  - the composed transcript note never contains both a diarization-failure clause and a diarization-success
    clause, and contains the real speaker count when diarization succeeded
  - the shutdown-during-import test from item 2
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

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app`.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

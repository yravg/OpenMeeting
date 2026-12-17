# Meetily Pro corrective build round 8: real local speaker diarization

Speaker diarization is the last headline Pro feature that is still simulated (segments are labelled
`Unattributed`). The full local pipeline has been validated on this machine; implement it for real.

## Validated pipeline (already proven here)

1. **Transcription** produces segments with real start and end times (already implemented with whisper.cpp).
2. **Speaker embeddings**: the WeSpeaker ResNet34 LM model in ONNX form
   (`onnx-community/wespeaker-voxceleb-resnet34-LM`) is installed at
   `~/Library/Application Support/MeetilyProRebuild/models/diarization/wespeaker_resnet34.onnx` (25 MB).
   Its inputs and outputs were confirmed with ONNX Runtime:
   - input `input_features`, shape `[B, T, 80]`, float32
   - output `last_hidden_state`, shape `[B, 256]`
3. **Features**: the model's own `preprocessor_config.json` gives the exact spec:
   16 kHz, 25 ms window (400 samples), 10 ms shift (160 samples), hamming window, 80 mel bins,
   dither 0, `snip_edges` true, minimum 9 frames. Mel filterbank from 20 Hz to 8 kHz, power spectrum,
   log energies (no DCT). This exact recipe produced embeddings that discriminate correctly:
   speech versus music cosine 0.37.
4. **Clustering**: cosine similarity with agglomerative centroid updating. Measured on a real two-speaker
   fixture: same-speaker cosine 0.97 to 0.99, different-speaker cosine -0.11 to -0.19, so a threshold near
   0.75 separates speakers cleanly. The validated prototype lives at
   `qa/speaker_embedding.py` in the repository and is the reference implementation to port.
5. **Runtime**: ONNX Runtime 1.32 and NumPy 2.4 are installed in a Python 3.11 virtual environment at
   `~/Library/Application Support/MeetilyProRebuild/venv` (created with `/opt/homebrew/bin/python3.11 -m venv`).
   The default `python3` on this machine is 3.15, where onnxruntime has no wheel, so the 3.11 interpreter
   must be used.

## What to build

### 1. A diarization helper the app can call

- Ship a helper script inside the app bundle (for example `Contents/Resources/diarize.py`) that the Rust app
  invokes, following the same pattern already used for `whisper-cli` and `llama-cli`:
  - input: the meeting audio path plus a JSON list of segments with `start`, `end` and `text`
  - output: a JSON list mapping each segment index to a speaker label, plus the 256-dimensional embedding of
    each segment
- The helper must use the configured Python interpreter and the configured ONNX model, compute the fbank
  features exactly as in the spec above, run the model, and cluster with the configured threshold.
- The helper must read the audio at 16 kHz mono; convert with ffmpeg first when needed, exactly as the
  transcription path already does.
- The app must report the real failure reasons: Python interpreter missing, ONNX Runtime missing, model
  missing, model unreadable, or the helper returning an error.

### 2. Settings

- Under Settings > Transcription (or a Speaker Diarization section): a Speaker Diarization switch, a
  configurable Python interpreter path, a configurable ONNX model path, a speaker similarity threshold, and a
  **Download Diarization Model** action that downloads the WeSpeaker ONNX model with real progress and a real
  size check afterwards.
- Show the real readiness state of the diarization backend, the real model path and the real threshold.

### 3. Speaker labels and profiles

- When diarization runs, label segments `Speaker 1`, `Speaker 2`, and so on by cluster, instead of
  `Unattributed`.
- Persist one 256-dimensional embedding per speaker profile. When a later meeting or a re-transcription
  produces a cluster, match it against the stored profile embeddings by cosine similarity with the same
  threshold and reuse that profile's display name.
- Renaming a speaker in the transcript must rename the matching profile, and "apply to all segments of this
  speaker" must keep working.
- Hand-edited speaker labels must still survive a re-transcription.

### 4. Honest behaviour

- If the diarization backend is not available, keep labelling segments `Unattributed` and say why in the UI.
  Never guess or fabricate speaker names.

## Verification

- Rust tests:
  - the diarization IPC path reports `missing python`, `missing model` and `ready` distinctly
  - the segment-to-speaker mapping merges correctly and the threshold is honoured
- An end-to-end test that uses the real fixture
  `~/Library/Application Support/MeetilyProRebuild/fixtures/two_speakers_16k.wav` (13.05 s, two different real
  voices interleaved, four utterances each) and asserts:
  - the transcript has real segments
  - the diarization step finds exactly 2 speakers
  - the utterances of the two voices land in two different speaker groups
- A DOM test that the Speaker Diarization settings, the model download action and the readiness state render.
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

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app`, run the real two-speaker fixture
  through the installed app and capture a screenshot showing two real speaker labels.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

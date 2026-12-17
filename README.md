# Meetily Pro Rebuild

Private reconstruction of the Meetily Pro desktop experience (macOS), built with Craft Anything, using the
installed Meetily Pro v1.11.2 app as the visual and behavioral reference and
[Zackriya-Solutions/meetily](https://github.com/Zackriya-Solutions/meetily) as the open-source foundation.

This is an independent recreation. It is not affiliated with, endorsed by, or licensed by Zackriya Solutions.

## Modes

- **Simple mode** reproduces the installed Meetily Pro v1.11.2 interface: Home, Meeting Notes, red
  Start Recording, light-blue Import Audio, gray Settings, About and version, and the five reference Settings
  tabs (General, Recordings, Transcription, Summary, PRO).
- **Full mode** keeps the richer MeetNote Pro feature set: Speaker Profiles, Templates, Integrations & API and
  the Advanced settings tab.

The toggle lives in Settings > General, persists across restarts, and defaults to Simple.

## What actually works (verified locally, not simulated)

| Area | Reality |
| --- | --- |
| Microphone | Native `cpal` capture to a real 16 kHz mono WAV, with live RMS levels driving the VU meters |
| Playback | Real `<audio>` element over a loopback-only HTTP server with range seeking, play/pause, speed, and click-to-seek from a transcript timestamp |
| Import | Native file picker, real container probing (`ffprobe` / `afinfo`), real duration, byte size and copy in the app data area |
| Transcription | Local **whisper.cpp** with ggml models: real transcription with real segment timestamps, multi-minute chunking, 16 kHz conversion |
| Diarization | Local **WeSpeaker ResNet34 ONNX** speaker embeddings with cosine clustering: real `Speaker 1`, `Speaker 2`, ... labels, profile embeddings matched across meetings |
| Summaries | Local **llama.cpp** with a GGUF model: the prompt is built from the selected template and the real transcript, and the reply is parsed back into the template structure, labelled `Local LLM` |
| Hosted providers | Real HTTP calls to Ollama (with live `/api/tags` discovery), OpenAI, Anthropic, Groq, OpenRouter and custom OpenAI-compatible endpoints |
| Exports | Markdown, JSON, TXT, **PDF** (`cupsfilter`) and **DOCX** (`textutil`), each verified by file signature and real byte size |
| Meeting detection | Real polling of running applications via `NSWorkspace`, honouring the nine ignored bundle ids and the clamped 15 s / 60 s delays |
| Floating pill | Real always-on-top `NSPanel` plus the in-app pill, with the persisted top/center anchor |
| Notifications | Real macOS notifications honoring the Settings switches |
| Global shortcut | Real `Cmd+Shift+R` registration with real status reporting |
| Gateway | Real loopback HTTP API on port 9876 with scoped keys, pairing, webhooks and a persisted audit log |
| Audio devices | Real device enumeration from `cpal`, and the selected device is the one the capture path opens |

## Deliberately not claimed

System-audio loopback capture is not linked, because macOS only exposes it through ScreenCaptureKit for
third-party apps; the app says so instead of pretending. Cloud providers need the user's own API key. The
Apple Speech framework is only an optional fallback and is labelled as possibly sending audio to Apple,
because this machine has no en-US on-device asset.

## Local runtimes installed on this Mac

| Runtime | Location |
| --- | --- |
| whisper.cpp CLI + ggml models | `~/Library/Application Support/MeetilyProRebuild/whisper/`, `.../models/ggml-*.bin` |
| llama.cpp CLI + GGUF model | `~/Library/Application Support/MeetilyProRebuild/llama/`, `.../models/Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` |
| ONNX Runtime + WeSpeaker model | `~/Library/Application Support/MeetilyProRebuild/venv/`, `.../models/diarization/wespeaker_resnet34.onnx` |
| Test audio fixtures | `~/Library/Application Support/MeetilyProRebuild/fixtures/` |

## Architecture

| Piece | Purpose |
| --- | --- |
| `app/src/main.rs` | Window, webview, IPC wiring, `--screenshot` and `--ipc-stdio` modes, Rust unit tests |
| `app/src/ipc.rs` | IPC command surface (meetings, transcripts, summaries, settings, templates, profiles, gateway, notifications, export/import, diarization) |
| `app/src/engine.rs` | Persistence, atomic writes, custom words, template-driven summaries, export, clipboard, storage probing |
| `app/src/audio.rs` | Microphone capture, loopback audio server, container probing, speech-energy segmentation |
| `app/src/whisper.rs` | Local Whisper provider: model verification, download, chunking, JSON parsing |
| `app/src/llm.rs` | Local LLM provider: prompt building, output parsing, hosted provider clients |
| `app/src/diarize.rs` | Speaker embedding helper invocation, readiness, model download, profile matching |
| `app/src/gateway.rs` | Notifications, loopback gateway, global shortcut |
| `app/src/macos_native.rs` | Floating pill panel, running-application detection |
| `app/web/index.html` | The whole UI: Simple/Full shell, meeting workspace, settings, templates, speakers, integrations |
| `app/tests/dom.test.mjs` | DOM + real Rust IPC end-to-end test |
| `app/scripts/` | macOS `.app` packaging and packaged smoke test |
| `app/FEATURE_PARITY.md` | Feature parity checklist enforced by tests |

State is persisted atomically under `~/Library/Application Support/pro.meetily.rebuild/`:
`state.json`, `secrets.json` (mode `0600`, never returned in the snapshot), `recordings/` and `exports/`.

## Build, test, package

```bash
cd app
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/dom.test.mjs
cargo build --release
bash scripts/package_macos_app.sh      # -> app/dist/Meetily Pro Rebuild.app
bash scripts/smoke_test_bundle.sh      # packaged IPC + persistence + export + import smoke test
```

## Independent QA harnesses (outside the builder)

```bash
bash qa/verify_rebuild.sh              # real-audio import assertions and UI parity markers
python3 qa/verify_full_pipeline.py     # real audio -> real transcript -> real model summary -> real exports
```

Both drive the packaged binary over its real IPC channel with the real audio fixtures.

## Reference-derived constants

`app/mechanics.json` and `app/MECHANICS.md` record values extracted from the installed binary: Silero VAD
parameters (16 kHz, 300 ms pre-roll, 400 ms redemption), EBU R128 target (-23 LUFS, 512-sample batching), the
custom-word edit-distance threshold (0.20), auto-record delays (15 s / 60 s with 3-300 s and 10-300 s clamps),
the nine default ignored recording apps, notification lead times (15 / 5 minutes), the floating pill anchor and
the gateway port (9876). Rust tests assert the values the app actually uses.

## Attribution

Upstream Meetily is MIT licensed, Copyright (c) 2024 Zackriya Solutions. See
<https://github.com/Zackriya-Solutions/meetily>.

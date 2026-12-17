# Meetily Pro Rebuild

Private reconstruction of the Meetily Pro desktop experience (macOS) built with Craft Anything, using the
installed Meetily Pro v1.11.2 app as the visual and behavioral reference and
[Zackriya-Solutions/meetily](https://github.com/Zackriya-Solutions/meetily) as the open-source foundation.

This is an independent recreation. It is not affiliated with, endorsed by, or licensed by Zackriya Solutions.

## What this is

A native macOS app (Rust `tao` + `wry` webview shell, single embedded HTML/JS front end) with a real
JavaScript-to-Rust IPC bridge.

- **Simple mode** reproduces the installed Meetily Pro v1.11.2 interface: Home, Meeting Notes, red
  Start Recording, light-blue Import Audio, gray Settings, About and version, and the five reference
  Settings tabs (General, Recordings, Transcription, Summary, PRO).
- **Full mode** keeps the richer reconstruction: Speaker Profiles, Templates, Integrations & API and the
  Advanced settings tab.

The mode toggle lives in Settings > General, persists across restarts, and defaults to Simple.

## Architecture

| Piece | Purpose |
| --- | --- |
| `app/src/main.rs` | Window, webview, IPC wiring, `--screenshot` and `--ipc-stdio` modes, Rust unit tests |
| `app/src/ipc.rs` | IPC command surface (bootstrap, meetings, transcripts, summaries, settings, templates, profiles, gateway, notifications, export/import) |
| `app/src/engine.rs` | Persistence, atomic writes, custom words, template-driven summaries, export, clipboard, storage and model-readiness probing |
| `app/src/models.rs` | Single source of truth for app state (`AppData`) and the separate secrets store |
| `app/web/index.html` | The whole UI: Simple/Full shell, meeting workspace, settings, templates, speakers, integrations |
| `app/tests/dom.test.mjs` | DOM + real Rust IPC end-to-end test |
| `app/scripts/` | macOS `.app` packaging and packaged smoke test |

State is persisted atomically under `~/Library/Application Support/pro.meetily.rebuild/`:

- `state.json` - meetings, transcripts, edits, summaries, templates, profiles, settings, mode
- `secrets.json` - API keys and license keys, mode `0600`, never returned in the normal snapshot
- `recordings/` - default recordings location and `exports/` output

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

The packaged bundle can be copied to `~/Applications/` and launched normally.

## Reference-derived constants

`app/mechanics.json` and `app/MECHANICS.md` record values extracted from the installed binary, including
Silero VAD parameters (16 kHz, 300 ms pre-roll, 400 ms redemption), EBU R128 target (-23 LUFS, 512-sample
batching), the custom-word edit-distance threshold (0.20), auto-record delays (15 s / 60 s with 3-300 s and
10-300 s clamps), the nine default ignored recording apps, notification lead times (15 / 5 minutes), the
floating pill anchor and the gateway port (9876). The Rust tests assert the values the app actually uses.

## Honest limitations

These are labeled in the UI and are not simulated as working:

- Live microphone and system audio capture backend
- ONNX diarization and bundled ASR model weights
- Local GGUF inference and live cloud AI provider calls
- OS-level floating pill window and global shortcut registration
- Live HTTP gateway server for the Integrations & API surface

Summaries are produced deterministically from the selected template and the transcript, and are clearly
marked as `Deterministic Local Summary` rather than being presented as model output.

## Attribution

Upstream Meetily is MIT licensed, Copyright (c) 2024 Zackriya Solutions. See
<https://github.com/Zackriya-Solutions/meetily>.

# OpenMeeting

Rust desktop recorder with a WebView UI, local transcription and summaries.
Read [the recording and summary handoff](docs/handoff/recording-summary.md) first.
The fixes are on codex/recording-summary. Main has independent work in progress.

From app run `cargo run` or use `MEETNOTE_DATA_DIR="$(mktemp -d)" cargo run -- --ipc-stdio` for isolated requests.
Validate with `cargo test -- --test-threads=1` and `cargo build && node --test tests/dom.test.mjs`.
Keep recordings, transcripts, settings, keys, models and bundles out of Git.
Preserve existing edits, keep summaries grounded in transcripts and respect manual Stop.
Update this file and the handoff and push the working branch before passing work on.

Teams capture needs the packaged macOS app. Test with synthetic fixtures first.
Teams Echo and AirPods were verified on one Mac. Keep auto-start off unless explicitly enabled. Never join or capture an ongoing call for testing.
See the handoff for local benchmarks and build commands.

Sandbox checks on codex/recording-summary cover simulated detection and saved-track replay. See the handoff for commands. Automatic detection requires the packaged helper and macOS 14.2+.

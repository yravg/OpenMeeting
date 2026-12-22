# Recording and summary recovery

> Continue in yravg/OpenMeeting on codex/recording-summary. Read AGENTS.md and this handoff, then app/src/ipc.rs, engine.rs, llm.rs, whisper.rs and app/web/index.html. Review the changes against 09da1cf before integrating with the independent edits on main. Run the serial Rust tests and DOM checks in AGENTS.md. Keep all personal data local.

| Status | Work | Evidence |
| --- | --- | --- |
| Done | ee4b756 manual Stop suppresses app detection until all meeting apps exit. New detection restarts the delay. | manual_stop_blocks_repeated_detection_until_apps_exit covers repeat polls, failures and reset. |
| Done | ee4b756 resolves missing GGUF selections in the configured directory, increases local generation allowance, skips blank audio and re-transcribes empty meetings with Local Whisper. | Missing-model test, empty transcript guard and installed app IPC fixture produced a transcript and Qwen summary. |
| Done | 4feac07 coalesces recording transitions and labels the sidebar action. 43f42e1 caches device probes off the UI thread. | Reopened one copy, verified idle, devices after the next IPC response and local transcription ready. |
| Part open | Old recording recovery | Blank audio markers and unreliable repeated text on retry. No transcript or summary saved. Prefer an independent source recording if available. |

## Next step

Review for integration. The original checkout already had extensive uncommitted changes including a streaming summary path absent from 09da1cf. The installed app was built with those changes plus these fixes. The branch isolates the fixes only. When bringing in streaming, keep the same empty transcript guard before starting the worker and the same 180 second minimum for local generation. Do not overwrite the original working tree.

## Verification and limits

The isolated branch passed 42 Rust tests. The combined checkout passed 58 Rust tests and 2 DOM tests. Run model-heavy suites separately as parallel suites exceeded the timeout. The installed app passed a saved-audio test with sp_LDC93S1.wav in temporary state. No fresh live microphone session or system loopback test. Device discovery can take until the next IPC response to appear. Detection tracks running apps, so leave auto-start off for manual control.

From app rebuild on macOS with
```sh
RUSTFLAGS="--remap-path-prefix=$HOME=/home" cargo build --release
/usr/bin/strip -S -x target/release/openmeeting
bash scripts/package_macos_app.sh
codesign --verify --deep --strict dist/OpenMeeting.app
```
The native strip step handles a local rust-objcopy libLLVM failure. Keep the generated dist directory untracked.

Local recovery data lives under ~/Library/Application Support/ai.openmeeting.app/repair.YLghgG. Quit all copies and back up current state before restoring before.json to the parent state.json if needed. This reverts meeting edits since backup. Previous bundles are previous-1.bundle and previous-2.bundle for ~/Applications and the original development dist folder respectively. Restore only if needed by copying to OpenMeeting.app. Recordings stay in the parent recordings directory.

# Recording and summary recovery

> Continue in yravg/OpenMeeting on codex/recording-summary. Read AGENTS.md and this handoff, then app/scripts/teams_audio.swift, app/src/{teams,live,ipc}.rs and app/web/index.html. Next check both tracks on a consenting Teams test call with the packaged macOS app and rerun the demo benchmarks. Review the changes against 09da1cf before integrating with the independent edits on main. Run the serial Rust tests and DOM checks in AGENTS.md. Keep all personal data local.

| Status | Work | Evidence |
| --- | --- | --- |
| Done | ee4b756 manual Stop suppresses app detection until all meeting apps exit. New detection restarts the delay. | manual_stop_blocks_repeated_detection_until_apps_exit covers repeat polls, failures and reset. |
| Done | ee4b756 resolves missing GGUF selections in the configured directory, increases local generation allowance, skips blank audio and re-transcribes empty meetings with Local Whisper. | Missing-model test, empty transcript guard and installed app IPC fixture produced a transcript and Qwen summary. |
| Done | 4feac07 coalesces recording transitions and labels the sidebar action. 43f42e1 caches device probes off the UI thread. | Reopened one copy, verified idle, devices after the next IPC response and local transcription ready. |
| Part open | Old recording recovery | Blank audio markers and unreliable repeated text on retry. No transcript or summary saved. Prefer an independent source recording if available. |

| Done | 66ccdca Simple sidebar, Settings, About origins, recording reminder, timer, title, captions, pause, Stop and subtitle exports | DOM with Rust IPC and simulated live rows. Local data retention defaults to Never. |
| Part open | 66ccdca opt-in Teams + microphone | Swift helper built. Rust checks cover silence, mixing, overlap, tail and timestamped two-source preview. Hardware and macOS permission flow unverified. |
| Open | Full parity | Meetrium reference 7b21cbd informed app audio, captions and SRT/VTT. Other product workflows including translation overlay remain separate. No Meetily hosted service, vendor licensing or equivalent Parakeet runtime verified. |

## Next step

Use the Teams desktop app on macOS 13+ with a consenting test partner. Choose Record Teams + Mic, grant microphone and Screen & System Audio Recording access, use headphones, speak distinct phrases on each side and verify the waiting indicator changes to Mic + Teams. Check both live labels, pause/resume, playback, final transcript, auto summary and no restart with Teams still open. Prefer explicit capture. The System Audio preference changes manual starts only. The preview works in windows of at least four seconds and can lag. Final recognition uses the mixed WAV and can lose source labels. Automatic detection still checks running apps.

Review for integration. The original checkout already had extensive uncommitted changes including a streaming summary path absent from 09da1cf. The installed app was built with those changes plus these fixes. The branch isolates the fixes only. When bringing in streaming, keep the same empty transcript guard before starting the worker and the same 180 second minimum for local generation. Do not overwrite the original working tree.

## Verification and limits

At 66ccdca the isolated branch passed 46 Rust tests and one DOM test. The combined checkout passed 62 Rust tests and 2 DOM tests. Run model-heavy suites separately as parallel suites exceeded the timeout. The installed app passed a saved-audio test with sp_LDC93S1.wav in temporary state. No fresh live microphone session or system loopback test. Device discovery can take until the next IPC response to appear. Detection tracks running apps, so leave auto-start off for manual control.

From app rebuild on macOS with
```sh
RUSTFLAGS="--remap-path-prefix=$HOME=/home" cargo build --release
/usr/bin/strip -S -x target/release/openmeeting
bash scripts/package_macos_app.sh
codesign --verify --deep --strict dist/OpenMeeting.app
```
The native strip step handles a local rust-objcopy libLLVM failure. Keep the generated dist directory untracked.

Local recovery data lives under ~/Library/Application Support/ai.openmeeting.app/repair.YLghgG. Quit all copies and back up current state before restoring before.json to the parent state.json if needed. This reverts meeting edits since backup. Previous bundles are previous-1.bundle and previous-2.bundle for ~/Applications and the original development dist folder respectively. Restore only if needed by copying to OpenMeeting.app. Recordings stay in the parent recordings directory.

## Speech benchmarks and installation

From app with macOS say, ffmpeg, local Whisper and Qwen2.5 1.5B Q4_K_M installed, run separately
```sh
bin="$HOME/Applications/OpenMeeting.app/Contents/MacOS/openmeeting"
python3 scripts/benchmark_local.py "$bin"
python3 scripts/benchmark_local.py "$bin" --model ggml-large-v3-turbo.bin
```
The combined signed package passed with base.en and the installed copy passed with large-v3-turbo. Both kept all 11 target terms across three synthetic clips in both speech and summary, paired both named commitments with deadlines and assigned no tasks for the podcast. This small check does not measure long-call accuracy. The older microphone-only WAV yielded repeated or blank text even with Turbo. Seek the original Teams audio or transcript before further recovery.

The two installed copies in ~/Applications and ~/Documents/Craft Anything/meetily-pro/app/dist passed codesign verification and matched the packaged executable. One was reopened in the background. In the private recovery directory above, pre-teams-1.bundle and pre-teams-2.bundle are rollback copies in that order. pre-teams-state.json is the pre-install state. verified-release.bundle preserves the combined build. Keep user data and any failed mix sidecars private.

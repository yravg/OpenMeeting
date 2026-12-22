# Recording and summary recovery

> Continue in yravg/OpenMeeting on codex/recording-summary. Read AGENTS.md and docs/handoff/recording-summary.md, then app/scripts/{teams_audio,meeting_alert}.swift, app/src/{teams,ipc,audio,llm}.rs and app/web/index.html. Start with the sandbox checks below. Next compare individual speaker attribution on a labeled offline fixture. Reserve live detection and Stop for a separately authorized packaged test with a consenting partner. Check simultaneous voices and reconnect. Run the serial Rust tests, DOM tests and three benchmark commands below. Preserve independent edits on main and keep all personal data local.

| Status | Work | Evidence |
| --- | --- | --- |
| Part open | c166834 offline long meeting replay | Both tracks decoded in sync by total duration and mixed to 4,038.19 seconds. Live long capture and individual remote speaker accuracy remain open. |
| Done | c166834, cd34c2c sandbox controller lifecycle and timing fixes | 50 serial Rust tests, DOM, dual_source_summary_benchmark and two overlapping Meetrium clips passed. |
| Part open | c166834 detector integration | Temporary binary with compiled helper reported running and idle. Without helper it reported unavailable. Zero starts in both cases. Auto-start remained off. |
| Done | ee4b756 manual Stop suppresses app detection until meeting activity clears. New detection restarts the delay. | manual_stop_blocks_repeated_detection_until_apps_exit covers repeat polls, failures and reset. |
| Done | ee4b756 resolves missing GGUF selections in the configured directory, increases local generation allowance, skips blank audio and re-transcribes empty meetings with Local Whisper. | Missing-model test, empty transcript guard and installed app IPC fixture produced a transcript and Qwen summary. |
| Done | 4feac07 coalesces recording transitions and labels the sidebar action. 43f42e1 caches device probes off the UI thread. | Reopened one copy, verified idle, devices after the next IPC response and local transcription ready. |
| Part open | Old recording recovery | Blank audio markers and unreliable repeated text on retry. No transcript or summary saved. Prefer an independent source recording if available. |
| Done | 66ccdca Simple sidebar, Settings, About origins, recording reminder, timer, title, captions, pause, Stop and subtitle exports | DOM with Rust IPC and simulated live rows. Local data retention defaults to Never. |
| Done | 2a4b7c4 Teams + microphone, per-source recognition, saved transcript and speaker tools | Two Teams Echo tests. The second yielded four segments across two sources, playback, one grounded action and idle after Stop. Speaker merge and count retested on private copies. |
| Done | 2a4b7c4 summary coverage | Local speech demos and 150-segment transcript checked beginning, middle and end. |
| Done | 1fbe4a6 device list | Core Audio property queries avoid a CPAL AudioUnitSetProperty hang after AirPods disconnected. Device test took 0.10 seconds. |
| Part open | 2a4b7c4 meeting notification | Native panel start, dismiss and countdown exit codes tested separately. Automatic capture lifecycle still needs a live test. |
| Open | Full parity | Meetrium reference 7b21cbd informed app audio, captions and SRT/VTT. Other product workflows including translation overlay remain separate. No Meetily hosted service, vendor licensing or equivalent Parakeet runtime verified. |

## Sandbox replay

From app run the following checks individually. The last command needs a local Meetily recording directory with audio_mic_post_aec.mp4 and audio_system.mp4. Restore those tracks from the original local recording folder if needed. The test uses temporary files and prints aggregate diagnostics only. Do not commit media or private transcript data.

```sh
cargo test unattended_lifecycle_with_silent_input
cargo test compressed_import_follows_playback_timestamps
OPENMEETING_REPLAY_DIR="$(echo ~/Movies/meetily-recordings/Meeting\ 22_12_26_14_58*)" cargo test replay_saved_tracks -- --ignored --nocapture
```

To repeat the public speech check with Meetrium checked out alongside OpenMeeting, run from app and point clips at its test/samples/cc0 folder if the worktree is elsewhere.

```sh
clips="$HOME/Developer/github/yravg/Meetrium/test/samples/cc0"
fixture=$(mktemp -d)
ffmpeg -v error -i "$clips/en-1.mp3" "$fixture/audio_mic_post_aec.mp4"
ffmpeg -v error -i "$clips/en-2.mp3" -af adelay=8000:all=1 -c:a alac "$fixture/audio_system.mp4"
OPENMEETING_REPLAY_DIR="$fixture" cargo test replay_saved_tracks -- --ignored --nocapture
```

December 22 private replay with ggml-base.en.bin took 200 seconds. Straight PCM conversion stretched the 4,038.064 second microphone track by 10.72 seconds. Timestamp-aware resampling brought both decoded durations within 1 ms of their container durations. Segment starts by third were 85/90/33 local and 201/173/157 system. The test checked sorted timestamps, bounds, coverage and mix length. Meetily had 712 rows and 10 detected speaker IDs. Different segmentation makes counts unsuitable as an accuracy score. No word alignment, speaker identity check or hosted request was performed.

The Meetrium fixture produced five local and four remote segments over 28 seconds with base.en. The previous Whisper no-timestamps flag produced only one block per source. Keep the original single-utterance mode up to five seconds because segment decoding misheard the existing short speech fixture. The Meetrium sample-library suite passed nine tests. For AAC encoding of delayed silence the local ffmpeg stalled, so use ALAC for the delayed fixture as shown.

The silent test drives the controller with simulated Zoom activity, alert responses and a fixture WAV. It checks failed polling, dismissal, countdown, explicit start, pause, resume, a temporary dropout, manual Stop and automatic end. The compiled Swift helper returned no active clients on this Mac. A live microphone, actual OS permission transitions and the native Teams tap remain untested in this session. The installed app was left unchanged.

## Live follow-up

Use a disposable profile with auto-start enabled only for the test. Confirm that idle Teams does not trigger the panel, check Don't start yet, then stop microphone use and begin a separate test call. Check countdown, Start now, pause/resume, manual Stop with the call still open, then a fresh call after disconnect. Compare distinct overlapping phrases, labels and timestamps with a reference. Do not record bystanders. Keep manual start as the default recommendation.

The packaged macOS 26+ path taps Teams processes using Core Audio with audio-only permission. Earlier supported versions use ScreenCaptureKit and need separate verification. The meeting detector checks microphone clients on macOS 14.2+. The first final transcript uses separate tracks. Playback and subsequent transcription use a mono mix, so reprocessing may lose source labels. The successful Echo run had two microphone and two Teams segments. Live captions heard the sentence twice. Final microphone recognition changed a name spelling and a preposition. The Teams playback supported the deadline and the revised local summary kept one action. This is a smoke test, not a word accuracy guarantee. The live run preceded the final menu and summary refinements. No unattended microphone test was performed.

Review for integration. The original checkout already had extensive uncommitted changes including a streaming summary path absent from 09da1cf. The installed app was built with those changes plus these fixes. The branch isolates the fixes only. When bringing in streaming, keep the same empty transcript guard before starting the worker and the same 180 second minimum for local generation. Do not overwrite the original working tree.

## Verification and limits

At 66ccdca the isolated branch passed 46 Rust tests and one DOM test. The combined checkout passed 62 Rust tests and 2 DOM tests. Run model-heavy suites separately as parallel suites exceeded the timeout. The installed app passed a saved-audio test with sp_LDC93S1.wav in temporary state. Device discovery can take until the next IPC response to appear.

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
python3 scripts/benchmark_local.py "$bin" --model ggml-large-v3-turbo.bin --timed
python3 scripts/benchmark_transcript.py "$bin"
cargo test dual_source_summary_benchmark -- --ignored --nocapture
```
The combined signed package passed with base.en and the installed copy passed with large-v3-turbo. Both kept all 11 target terms across three synthetic clips in both speech and summary, paired both named commitments with deadlines and assigned no tasks for the podcast. This small check does not measure long-call accuracy. The older microphone-only WAV yielded repeated or blank text even with Turbo. Seek the original Teams audio or transcript before further recovery.

The two installed copies in ~/Applications and ~/Documents/Craft Anything/meetily-pro/app/dist passed codesign verification and matched the packaged executable. One was reopened in the background. In the private recovery directory above, pre-teams-1.bundle and pre-teams-2.bundle are rollback copies in that order. pre-teams-state.json is the pre-install state. verified-release.bundle preserves the combined build. Keep user data and any failed mix sidecars private.

## December 22 verification

02d2405 keeps a short model decision only when the complete action matches the transcript. It fixes a parser regression found in both suites. 5aa518b handles a repeated model output that shortened a task but quoted the same commitment. A regression test keeps a distinct task with a different quote. The timed audio fixture uses 1,328 seconds of mostly silence with speech at seconds 0, 665 and 1,319. The separate dense test uses 150 text segments without audio. Neither is a recovery of the historical recording. The dual-source test uses synthesized speech and checks both channels. Run these tests sequentially to avoid competing for the local inference engine.

At final UI review Simple mode opened with Record Teams + Mic, Default Microphone and auto-start off. Auto Summary was on. Refresh showed an output but no physical input after AirPods disconnected. Reconnect before a live test. The saved Echo summary showed one action and a 42-second player. No external participant or network integration was tested.

The latest installed build includes uncommitted main work. Under the private recovery directory, release.1FMt5z contains the immediately preceding 1.bundle, 2.bundle and state.json in the same installation order. Quit both apps and back up newer state before rollback. Copy the chosen bundle back under its OpenMeeting.app name and verify its signature. Keep current state unless restoring an explicit snapshot is necessary. Restoring an earlier state can hide newer meetings.

Final 5aa518b checks passed in the combined checkout with 64 serial Rust tests, the explicit dual-source benchmark and both DOM tests. The installed executable passed all three short audio cases, the timed audio case and the dense transcript benchmark with the three expected action timestamps at 00:00, 10:42 and 21:51. The isolated branch passed 48 serial Rust tests and its DOM test. The signed combined artifact is latest-verified.bundle in the private recovery directory. The standalone branch excludes independent main edits and cannot reproduce that combined binary alone.

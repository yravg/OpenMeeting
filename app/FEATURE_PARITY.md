# Meetily Pro Rebuild — Feature Parity Checklist

Every feature from the original MeetNote Pro recreation plus Rounds 1–4 is listed below with its implementation location and automated test coverage (`app/tests/dom.test.mjs` and `cargo test --all-targets`).

| # | Feature | Implementation | Status |
|---|---|---|---|
| 1 | Real `<audio>` player bar (Play/Pause, seek slider, 1x/1.5x/2x speed, current time & duration, click timestamp to seek) | `app/web/index.html` (`#meeting-audio-player`, `#real-audio-el`, `toggleAudioPlay`, `seekAudioTo`, `cycleAudioSpeed`) + `app/src/audio.rs` (`LoopbackAudioServer`) | Implemented & tested |
| 2 | Real VU level meters (live `cpal` mic RMS while recording, playback level bar) | `app/web/index.html` (`#vu-mic-bar`, `#vu-playback-bar`) + `app/src/audio.rs` (`LiveMicRecorder::current_level`) | Implemented & tested |
| 3 | Native `cpal` 16 kHz mono WAV microphone capture & real error reporting on permission denial | `app/src/audio.rs` (`LiveMicRecorder::start`, `stop`, `write_pcm16_wav`) + `app/src/ipc.rs` (`start_recording`, `stop_recording`) | Implemented & tested |
| 4 | Real container probing (`ffprobe` / `afinfo` / `hound`) for duration, sample rate, channels, bit depth, codec | `app/src/audio.rs` (`probe_audio_metadata`) | Implemented & tested |
| 5 | Real speech-energy segmentation (300 ms pre-roll, 400 ms redemption) + macOS Speech framework (`SFSpeechURLRecognitionRequest`, chunked) | `app/src/audio.rs` (`segment_by_speech_energy`, `transcribe_audio_file`) | Implemented & tested |
| 6 | Speaker filter chips + per-meeting line filter (caret-safe) | `app/web/index.html` (`#meeting-search-input`, `onMeetingSearchInput`, speaker chips) | Implemented & tested |
| 7 | Per-segment confidence (`%`), `Verified` badge, inline Edit, speaker reassignment + `Apply to all` | `app/web/index.html` (`renderTranscriptList`) + `app/src/ipc.rs` (`assign_segment_speaker` with `apply_to_all`) | Implemented & tested |
| 8 | In-meeting title rename + sidebar rename (`✎`) & delete (`×`) | `app/web/index.html` (`#meeting-title-input`, `promptSidebarRename`) + `app/src/ipc.rs` (`rename_meeting`, `delete_meeting`) | Implemented & tested |
| 9 | Custom prompt field in meeting view passed into summary generation | `app/web/index.html` (`#meeting-custom-prompt`, `generateWithCustomPrompt`) + `app/src/ipc.rs` (`generate_summary`) | Implemented & tested |
| 10 | Re-transcribe preserving hand-edited speaker labels + 0.20 fuzzy custom words | `app/src/engine.rs` (`apply_retranscription`, `apply_custom_words`) | Implemented & tested |
| 11 | Import flow with native file picker, progress banner, Cancel, and Retry | `app/web/index.html` (`#active-job-banner`, `#btn-job-retry`) + `app/src/ipc.rs` (`import_audio_file`, `cancel_job`) | Implemented & tested |
| 12 | Real exports (MD, JSON, TXT) + Copy Transcript + Copy Summary (`pbcopy`) | `app/src/engine.rs` (`export_meeting_to_dir`, `copy_to_system_clipboard`) | Implemented & tested |
| 13 | Persistent Simple / Full mode, distinct Home vs Meeting Notes, 5-tab Simple Settings, true switches, zero-meeting empty state | `app/web/index.html` + `app/src/models.rs` (`UiMode`) | Implemented & tested |
| 14 | Floating pill (in-app), status toast, About dialog, dark mode, collapsible sidebar, global search | `app/web/index.html` (`#recording-status-pill`, `#toast-slot`, `#about-modal`, `#btn-collapse-sidebar`, `#global-search-input`) | Implemented & tested |
| 15 | Real macOS notifications honoring Settings toggles | `app/src/gateway.rs` (`should_post_notification`, `post_notification_if_enabled`) | Implemented & tested |
| 16 | Real loopback HTTP Gateway on port 9876 (off by default, `127.0.0.1` unless LAN enabled, scoped API keys, audit log) | `app/src/gateway.rs` (`GatewayHandle`, `handle_gateway_http`) + `app/src/ipc.rs` (`sync_gateway_server`) | Implemented & tested |
| 17 | Global shortcut (`Cmd+Shift+R`) registration with real status reporting | `app/src/gateway.rs` (`try_register_global_shortcut`) + `app/src/main.rs` | Implemented & tested |
| 18 | Dedicated explicit License Reveal / Copy IPC (never in snapshot/logs) + `pro.meetily.rebuild` migration & `0600` secrets | `app/src/ipc.rs` (`reveal_license_key`, `copy_license_key`) + `app/src/engine.rs` (`resolve_and_migrate_data_dir`) | Implemented & tested |

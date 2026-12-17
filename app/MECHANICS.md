# Reference mechanics (Meetily Pro v1.11.2) — extracted constants and behaviour

Extracted by disassembling ``Meetily Pro.app/Contents/MacOS/MeetilyPro` (the installed v1.11.2 reference app)` (Mach-O arm64, unstripped Rust/Tauri binary) with `objdump`/`nm`/`otool`, inspecting `__TEXT,__const` data, and reading bundled resources (`Contents/Resources/templates/*.json`, `Contents/Resources/resources/models/diarization/manifest.json`).

---

## 1. Audio Pipeline, EBU R128 Loudness & Silero VAD

- **Silero VAD** (`audio::vad::continuous::ContinuousVadProcessor::new_with_params` at `0x100ac0180`, `audio::vad::channel::ChannelVadProcessor::new` at `0x100d47838`, `audio::vad::smoothed::SmoothedVadProcessor::new` at `0x100ad6634`):
  - Sample rate: `16000` Hz (`0x100ac01b4`: `mov w8, #0x3e80`), also accepts `8000` Hz.
  - Pre-roll / min speech duration: `300` ms (`0x100ac01ec`: `0x11e1a300` ns = `300_000_000` ns).
  - Redemption / silence padding duration: `400` ms (`0x100ac01fc`: `0x17d78400` ns = `400_000_000` ns).
  - VAD probability threshold: `0.50` *(estimated — passed in via `s0` argument to `new_with_params` at `0x100ac01ac`)*.
- **EBU R128 Loudness Normalizer** (`audio::audio_processing::LoudnessNormalizer::normalize_loudness` at `0x100a2a634`, `LoudnessNormalizer::new` at `0x100a2a98c`):
  - Target loudness: `-23.0` LUFS (`0x100a2a6a4`: `fmov d8, #-23.00000000`).
  - Linear gain conversion formula: `gain = 10.0_f64.powf((target_lufs - measured_lufs) / 20.0)` (`0x100a2a6a8`: `fmov s9, #20.00000000`).
  - Frame batch size fed to `ebur128::EbuR128::add_frames_f32`: `512` samples (`0x100a2a71c`: `cmp x28, #0x1ff`).
  - Also includes Acoustic Echo Cancellation (`0x1006e2c34`), Noise Suppression (`0x1009a1570`), and True Peak Limiter (`0x1009ba9c0`).
- **Live Transcript Flush Cadence**: `2.5` s *(estimated — dynamic VAD segment boundary in `audio::live_branch::spawn_live_thread` at `0x101048240`)*.

---

## 2. Transcription Engines & Custom Words

- **Whisper (Local)** (`audio::retranscription::get_or_init_whisper` at `0x100328e14`, `whisper_engine::huggingface::scan_custom_models` at `0x1011bb288`):
  - Default model: `ggml-small.bin` (12 built-in models: `tiny`, `tiny-q5_1`, `base`, `base-q5_1`, `small`, `small-q5_1`, `medium`, `medium-q5_0`, `large-v3`, `large-v3-q5_0`, `large-v3-turbo`, `large-v3-turbo-q5_0`).
- **Parakeet ONNX (Local Pro)** (`audio::retranscription::get_or_init_parakeet` at `0x10032a370`):
  - Default model: `parakeet-tdt-0.6b-v3-int8` (variants: `parakeet-tdt-0.6b-v3-int8`, `parakeet-tdt-0.6b-v3-fp32`, `parakeet-tdt-0.6b-v2-int8`).
- **Cloud Providers** (`audio::import::get_remote_provider_config` at `0x10032e540`):
  - Groq (`https://api.groq.com/openai`, `whisper-large-v3-turbo`), OpenAI (`https://api.openai.com`, `whisper-1`), Together AI (`https://api.together.xyz`), Fireworks AI (`https://api.fireworks.ai`, `whisper-v3`), Deepgram (`wss://api.deepgram.com/v1/listen`, `nova-3`/`nova-2`), AssemblyAI (`wss://api.assemblyai.com/v2/realtime/ws`, `universal`), OpenAI-Compatible.
- **Custom Words Config** (`whisper_engine::WhisperEngine::load_custom_words_config` at `0x100efb7b0`, fallback default at `0x100efba84`):
  - `enabled`: `true` (`0x100efba84`: `mov w8, #0x1`).
  - `matching_threshold`: `0.20` (`0x100efba8c`: `0x3e4ccccd` = IEEE-754 `0.20_f32` max normalized edit distance).

---

## 3. Speaker Diarization & Identification (Pro)

- **Speaker Identification Config** (`config::speaker_identification::SpeakerIdentificationConfig::default` at `0x100c57ac0`):
  - Default mode: `"channel"` (`0x100c57aec`..`0x100c57b00`: bytes `"channel"`).
  - Default local microphone label: `"Host"` (`0x100c57b1c`: bytes `"Host"`).
- **Diarization Pipeline** (`audio::diarization::service` at `0x102be0a1c`, `match_clusters_to_profiles` at `0x1011bbbf0`, `resources` at `0x101112acc`):
  - 6 bundled artifacts (`segmentation-3.0-fp16.onnx`, `wespeaker-resnet34-LM.onnx`, `wespeaker-backbone.onnx`, `wespeaker-fc.npz`, `plda.npz`, `xvec_transform.npz`).
  - Preserves hand-edited speaker labels across re-transcription (`snapshot_speaker_labels` at `0x10037c818`, `restore_speaker_labels` at `0x10037c120`).

---

## 4. AI Summarization & Templates

- **Built-in Local LLM Models** (`summary::summary_engine::model_manager::list_models` at `0x1011bbae0`, backed by `llama-helper`):
  - `Qwen3.5-4B-Q4_K_M.gguf`, `Qwen3.5-2B-Q4_K_M.gguf`, `gemma-3-4b-it-Q4_K_M.gguf`, `gemma-3-1b-it-Q8_0.gguf`.
- **Other Providers**: Ollama (default `http://localhost:11434`), OpenAI, Anthropic (`0x10117636c`), Groq, OpenRouter, Custom OpenAI-Compatible (`0x100326e60`).
- **Cancel Drain Timeout**: `35` s (`jobs::manager` at `0x1011bb4ac`).
- **5 Built-in Templates** (`Contents/Resources/templates/*.json`): Standard Meeting Notes, Daily Standup, Project Sync / Status Update, Retrospective (Agile), Client / Sales Meeting.

---

## 5. Auto Meeting Detection, Floating Pill & Notifications (Pro)

- **Auto Meeting Detection** (`config::meeting_detection::parse_config_or_default` at `0x100c406d0`, `MeetingDetectionConfig::clamp_auto_record_delays` at `0x100c2d498`):
  - `check_interval_seconds`: `5` s (`0x102f8aca0` qword 0 = `5`).
  - `auto_record_start_delay_seconds`: default `15` s (`0x102f8aca0` qword 1 = `15`), clamped to `3..=300` s (`0x100c2d4b4`: `cmp x9, #0x3`; `0x100c2d4c0`: `cmp x10, #0x12c`).
  - `auto_record_end_delay_seconds`: default `60` s (`0x100c40854`: `mov w8, #0x3c`), clamped to `10..=300` s (`0x100c2d584`: `cmp x8, #0xa`; `0x100c2d590`: `cmp x9, #0x12c`).
  - Defaults: `enabled = true`, `show_notifications = true`, `auto_record_start_enabled = false`, `auto_record_end_enabled = false` (`0x100c40840`: `mov w8, #0x101`).
  - `default_ignored_apps` (`0x100c402b4`, 9 bundle IDs): `com.obsproject.obs-studio` (`0x102fa8c0e`), `so.cap.desktop` (`0x102fa8c27`), `com.apple.QuickTimePlayerX` (`0x102fa8c35`), `com.telestream.screenflow9` (`0x102fa8c4f`), `com.techsmith.camtasia2021` (`0x102fa8c69`), `com.reincubate.camostudio` (`0x102fa8c83`), `com.ecamm.EcammLive` (`0x102fa8c9c`), `com.loom.desktop` (`0x102fa5e50`), `us.zoom.ringcentral` (`0x102fa8caf`).
- **Floating Recording Pill & Global Shortcut** (`config::global_shortcut::default_floating_button_position` at `0x100f30b2c`, `read_config_at` at `0x100f30580`):
  - Default floating button position: `vertical = "top"` (`0x100f30b54`..`0x100f30b60`), `horizontal = "center"` (`0x100f30b78`).
  - Default shortcut string: `Cmd+Shift+R` *(estimated — `custom_shortcut` defaults to `None` in `read_config_at` at `0x100f30600`)*.
- **Notification Settings** (`notifications::settings::NotificationSettings::default` at `0x100afe5a0`, const table at `0x102f70650`):
  - `meeting_reminder_minutes`: `[15, 5]` (15 min and 5 min before meeting; `0x102f70650` = `<QQ (15, 5)`).
- **Local Agent API Gateway** (`gateway::admin` at `0x100be6920`):
  - Default port: `9876` (`127.0.0.1:9876`), webhook allowlist example `127.0.0.1:5678`, scoped API keys, pairing window, and audit log (`0x1003831b8`).
- **Window Geometry**: default `1280 x 820`, min `960 x 640` *(estimated)*.

use crate::audio::{probe_audio_metadata, LiveMicRecorder, LoopbackAudioServer};
use crate::diarize::{
    check_diarization_readiness, diarize_meeting_segments, download_diarization_model,
};
use crate::engine::*;
use crate::gateway::{post_notification_if_enabled, GatewayHandle, GatewaySharedState};
use crate::llm::{
    check_llama_readiness, discover_ollama_models, download_gguf_model, generate_hosted_summary,
    generate_local_llm_summary,
};
use crate::macos_native::{
    clamped_detection_timings, classify_running_bundle_ids, poll_running_bundle_ids,
};
use crate::models::*;
use crate::whisper::{check_whisper_readiness, download_ggml_model, transcribe_with_local_whisper};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Deserialize)]
pub struct IpcRequest {
    pub id: u64,
    pub cmd: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppSnapshot {
    pub data: AppData,
    pub shows_pro_sidebar_nav: bool,
    pub storage: StorageInfo,
    pub usage: UsageStats,
    pub models: Vec<ModelReadiness>,
    pub whisper: WhisperReadiness,
    pub llama: LlamaReadiness,
    pub diarization: DiarizationReadiness,
    pub ollama: OllamaStatus,
    pub capture: CaptureCapability,
    pub detection: MeetingDetectionState,
    pub active_job: Option<ActiveJobState>,
    pub audio_server_port: u16,
    pub is_recording: bool,
    pub recording_meeting_id: Option<String>,
    pub live_preview: crate::live::Preview,
    pub live_names: [String; 2],
    pub paused: bool,
    pub includes_teams: bool,
    pub mic_signal: bool,
    pub teams_interrupted: bool,
    pub recording_elapsed_seconds: f64,
    pub mic_level: f32,
    pub gateway_running: bool,
    pub gateway_bound_addr: Option<String>,
    pub shortcut_registered: bool,
    pub shortcut_status: String,
    pub last_import_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IpcResponse {
    pub id: u64,
    pub ok: bool,
    pub message: Option<String>,
    pub error: Option<String>,
    pub result: Option<Value>,
    pub snapshot: AppSnapshot,
}

pub type BgImportHandle = std::thread::JoinHandle<Result<(Meeting, Vec<SpeakerProfile>), String>>;

pub struct AppController {
    pub data_dir: PathBuf,
    pub data: AppData,
    pub secrets: SecretsStore,
    pub active_job: Option<ActiveJobState>,
    pub audio_server: Option<LoopbackAudioServer>,
    preview: Option<crate::live::Live>,
    live_names: [String; 2],
    teams_capture: Option<crate::teams::TeamsCapture>,
    teams_interrupted: bool,
    pub live_recorder: Option<LiveMicRecorder>,
    pub recording_meeting_id: Option<String>,
    pub gateway_handle: Option<GatewayHandle>,
    pub shortcut_registered: bool,
    pub shortcut_status: String,
    pub last_import_path: Option<String>,
    pub diarization_readiness: DiarizationReadiness,
    pub ollama_status: OllamaStatus,
    pub summary_cancel_flag: Arc<AtomicBool>,
    pub detection_state: MeetingDetectionState,
    auto_start_blocked: bool,
    show_meeting_alerts: bool,
    meeting_alert: Option<std::process::Child>,
    alert_bundle: String,
    pub alert_error: Option<String>,
    pub detected_since: Option<Instant>,
    pub absent_since: Option<Instant>,
    pub last_detection_poll: Option<Instant>,
    pub recording_was_auto_started: bool,
    pub shutdown_requested: Arc<AtomicBool>,
    pub pending_bg_import: Option<BgImportHandle>,
}

impl AppController {
    pub fn new(data_dir: PathBuf) -> Self {
        let (mut data, secrets) = load_state_from_dir(&data_dir);
        if expire_local_recordings(&mut data) {
            let _ = save_state_to_dir(&data_dir, &data, &secrets);
        }
        let audio_server = LoopbackAudioServer::start().ok();
        if let Some(ref srv) = audio_server {
            for m in &mut data.meetings {
                if let Some(ref ap) = m.audio_path {
                    let p = PathBuf::from(ap);
                    if p.is_file() {
                        srv.register_meeting_audio(&m.id, p);
                        m.audio_url = Some(srv.url_for(&m.id));
                    }
                }
            }
        }
        let ollama_endpoint = data.summary.ollama_endpoint.clone();
        let detection_enabled = data.pro.meeting_detection_enabled;
        let diarization_readiness = check_diarization_readiness(
            &data.pro.diarization_python_path,
            &data.pro.diarization_model_path,
            data.pro.diarization_threshold,
        );
        let mut ctrl = Self {
            data_dir,
            data,
            secrets,
            active_job: None,
            audio_server,
            preview: None,
            live_names: ["You".into(), "Guest".into()],
            teams_capture: None,
            teams_interrupted: false,
            live_recorder: None,
            recording_meeting_id: None,
            gateway_handle: None,
            shortcut_registered: false,
            shortcut_status: "Not registered (headless/IPC mode)".into(),
            last_import_path: None,
            diarization_readiness,
            ollama_status: OllamaStatus {
                running: false,
                endpoint: ollama_endpoint,
                models: Vec::new(),
                message: "Click Refresh Ollama Models to probe /api/tags.".into(),
            },
            summary_cancel_flag: Arc::new(AtomicBool::new(false)),
            detection_state: MeetingDetectionState {
                enabled: detection_enabled,
                running: false,
                detected_apps: Vec::new(),
                last_checked_at: None,
                auto_started_count: 0,
                pending_start_seconds: None,
                pending_end_seconds: None,
                status_message: "Ready to poll NSWorkspace runningApplications.".into(),
            },
            auto_start_blocked: false,
            show_meeting_alerts: false,
            meeting_alert: None,
            alert_bundle: String::new(),
            alert_error: None,
            detected_since: None,
            absent_since: None,
            last_detection_poll: None,
            recording_was_auto_started: false,
            shutdown_requested: Arc::new(AtomicBool::new(false)),
            pending_bg_import: None,
        };
        ctrl.poll_meeting_detection_tick(true);
        if ctrl.data.gateway.enabled {
            ctrl.sync_gateway_server();
        }
        ctrl
    }

    pub fn set_shortcut_status(&mut self, registered: bool, status: String) {
        self.shortcut_registered = registered;
        self.shortcut_status = status;
    }

    fn build_gateway_shared(&self) -> GatewaySharedState {
        let meetings_json =
            serde_json::to_string(&self.data.meetings).unwrap_or_else(|_| "[]".into());
        let mut transcripts_by_id = HashMap::new();
        for m in &self.data.meetings {
            if let Ok(t) = serde_json::to_string(&m.segments) {
                transcripts_by_id.insert(m.id.clone(), t);
            }
        }
        let mut keys = Vec::new();
        for k in &self.data.gateway.keys {
            if let Some(tok) = self.secrets.gateway_tokens.get(&k.id) {
                keys.push((tok.clone(), k.clone()));
            }
        }
        GatewaySharedState {
            meetings_json,
            transcripts_by_id,
            keys,
            audit_log: self.data.gateway.audit_log.clone(),
        }
    }

    pub fn sync_gateway_server(&mut self) {
        // Pull back any new audit log entries before restarting/updating
        if let Some(ref h) = self.gateway_handle {
            if let Ok(st) = h.shared.lock() {
                self.data.gateway.audit_log = st.audit_log.clone();
            }
        }
        if !self.data.gateway.enabled {
            self.gateway_handle = None;
            return;
        }
        let desired_host = if self.data.gateway.lan_bind {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        let desired_addr = format!("{desired_host}:{}", self.data.gateway.port);
        let needs_restart = self
            .gateway_handle
            .as_ref()
            .map(|h| h.bound_addr != desired_addr)
            .unwrap_or(true);
        if needs_restart {
            self.gateway_handle = None;
            let shared = Arc::new(Mutex::new(self.build_gateway_shared()));
            if let Ok(h) =
                GatewayHandle::start(self.data.gateway.port, self.data.gateway.lan_bind, shared)
            {
                self.gateway_handle = Some(h);
            }
        } else if let Some(ref h) = self.gateway_handle {
            if let Ok(mut st) = h.shared.lock() {
                *st = self.build_gateway_shared();
            }
        }
    }

    pub fn snapshot(&self) -> AppSnapshot {
        let mut data_clone = self.data.clone();
        if let Some(ref h) = self.gateway_handle {
            if let Ok(st) = h.shared.lock() {
                data_clone.gateway.audit_log = st.audit_log.clone();
            }
        }
        let (is_rec, elapsed, level) = match &self.live_recorder {
            Some(r) => (true, r.elapsed_seconds(), r.current_level()),
            None => (false, 0.0, 0.0),
        };
        let whisper = check_whisper_readiness(
            &data_clone.transcription.whisper_binary_path,
            &data_clone.transcription.whisper_models_dir,
            &data_clone.transcription.model,
        );
        let llama = check_llama_readiness(
            &data_clone.summary.llama_binary_path,
            &data_clone.summary.llama_models_dir,
            &data_clone.summary.model,
        );
        let models = check_model_readiness(Path::new(&data_clone.transcription.whisper_models_dir));
        let active_mic = self
            .live_recorder
            .as_ref()
            .map(|r| r.active_device_name.clone());
        AppSnapshot {
            shows_pro_sidebar_nav: data_clone.ui_mode.shows_pro_sidebar_nav(),
            storage: compute_storage_info(&data_clone.general.recordings_location),
            usage: data_clone.compute_usage_stats(),
            data: data_clone,
            models,
            whisper,
            llama,
            diarization: self.diarization_readiness.clone(),
            ollama: self.ollama_status.clone(),
            capture: probe_capture_capability(active_mic),
            detection: self.detection_state.clone(),
            active_job: self.active_job.clone(),
            audio_server_port: self.audio_server.as_ref().map(|s| s.port).unwrap_or(0),
            is_recording: is_rec,
            recording_meeting_id: self.recording_meeting_id.clone(),
            live_names: self.live_names.clone(),
            live_preview: self
                .preview
                .as_ref()
                .and_then(|live| live.preview.lock().ok().map(|v| v.clone()))
                .unwrap_or_default(),
            paused: self
                .live_recorder
                .as_ref()
                .is_some_and(|r| r.paused.load(Ordering::Relaxed)),
            includes_teams: self.teams_capture.is_some(),
            mic_signal: self
                .live_recorder
                .as_ref()
                .is_some_and(|r| r.has_signal.load(Ordering::Relaxed)),
            teams_interrupted: self.teams_interrupted,
            recording_elapsed_seconds: elapsed,
            mic_level: level,
            gateway_running: self.gateway_handle.is_some(),
            gateway_bound_addr: self.gateway_handle.as_ref().map(|h| h.bound_addr.clone()),
            shortcut_registered: self.shortcut_registered,
            shortcut_status: self.shortcut_status.clone(),
            last_import_path: self.last_import_path.clone(),
        }
    }

    fn persist(&mut self) -> Result<(), String> {
        self.data.recordings.clamp_auto_record_delays();
        sync_secret_flags(&mut self.data, &self.secrets);
        if let Some(ref h) = self.gateway_handle {
            if let Ok(mut st) = h.shared.lock() {
                *st = self.build_gateway_shared();
            }
        }
        save_state_to_dir(&self.data_dir, &self.data, &self.secrets)
    }

    fn ok_resp(&self, id: u64, message: Option<String>, result: Option<Value>) -> IpcResponse {
        let safe_msg = message.map(|m| sanitize_log_text(&m, &self.secrets));
        IpcResponse {
            id,
            ok: true,
            message: safe_msg,
            error: None,
            result,
            snapshot: self.snapshot(),
        }
    }

    fn err_resp(&self, id: u64, err: impl Into<String>) -> IpcResponse {
        let safe_err = sanitize_log_text(&err.into(), &self.secrets);
        IpcResponse {
            id,
            ok: false,
            message: None,
            error: Some(safe_err),
            result: None,
            snapshot: self.snapshot(),
        }
    }

    pub fn start_recording_internal(
        &mut self,
        title_override: Option<String>,
        auto_started: bool,
        include_teams: bool,
    ) -> Result<(String, String), String> {
        if self.live_recorder.is_some() {
            return Err("Recording is already in progress".to_string());
        }
        let now = Local::now();
        let mid = format!("mtg-rec-{}", now.format("%Y%m%d%H%M%S%3f"));
        let wav_path =
            PathBuf::from(&self.data.general.recordings_location).join(format!("{mid}.wav"));
        let preferred = self.data.recordings.default_mic_device.clone();
        if include_teams && preferred == "Microsoft Teams Audio" {
            return Err("Choose a physical microphone or System Default Microphone. Microsoft Teams Audio is a virtual device.".into());
        }
        let mut teams = if include_teams {
            Some(crate::teams::TeamsCapture::prepare(&wav_path)?)
        } else {
            None
        };
        let recorder = LiveMicRecorder::start(wav_path.clone(), Some(&preferred))?;
        let mut active_device = recorder.active_device_name.clone();
        if let Some(capture) = teams.as_mut() {
            capture.begin()?;
            active_device.push_str(" + Microsoft Teams");
        }
        self.preview = Some(crate::live::Live::start(
            wav_path.clone(),
            include_teams,
            self.data_dir.clone(),
            self.data.transcription.clone(),
        ));
        self.live_names = ["You".into(), "Guest".into()];
        self.teams_capture = teams;
        self.teams_interrupted = false;
        let title =
            title_override.unwrap_or_else(|| format!("New Meeting · {}", now.format("%-I:%M %p")));
        let m = Meeting {
            id: mid.clone(),
            title,
            created_at: now.format("%Y-%m-%d %H:%M").to_string(),
            duration_seconds: Some(0.0),
            status: MeetingStatus::Recording,
            engine_used: format!(
                "cpal ({active_device}) + {}",
                self.data.transcription.provider
            ),
            model_used: self.data.transcription.model.clone(),
            audio_path: Some(wav_path.to_string_lossy().to_string()),
            audio_size_bytes: Some(0),
            audio_sample_rate: Some(16000),
            audio_channels: Some(1),
            audio_bit_depth: Some(16),
            audio_codec: Some("pcm_s16le".into()),
            audio_modified_at: Some(now.format("%Y-%m-%d %H:%M").to_string()),
            audio_url: None,
            transcription_note: Some(format!(
                "Recording live 16 kHz mono WAV from '{}'...",
                active_device
            )),
            diarized: self.data.pro.diarization_enabled,
            segments: Vec::new(),
            summary: None,
        };
        self.data.meetings.insert(0, m);
        self.data.selected_meeting_id = Some(mid.clone());
        self.recording_meeting_id = Some(mid.clone());
        self.close_alert();
        self.live_recorder = Some(recorder);
        self.recording_was_auto_started = auto_started;
        if auto_started {
            self.detection_state.auto_started_count += 1;
        }
        if self.data.recordings.recording_start_notification {
            post_notification_if_enabled(
                &self.data,
                "recording_started",
                "Meetily Pro",
                &format!("Microphone recording started on {active_device} (16 kHz WAV)."),
            );
        }
        let _ = self.persist();
        Ok((mid, active_device))
    }

    fn close_alert(&mut self) {
        if let Some(mut child) = self.meeting_alert.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    // Called on each UI tick before checking the deadline so a dismissal wins.
    pub fn handle_alert(&mut self) {
        let Some(alert) = self.meeting_alert.as_mut() else {
            return;
        };
        if self.live_recorder.is_some() || !self.data.pro.meeting_detection_enabled {
            self.close_alert();
            return;
        }
        let code = match alert.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) => status.code(),
            Err(_) => None,
        };
        self.close_alert();
        self.resolve_alert(code, poll_running_bundle_ids);
    }

    fn resolve_alert(
        &mut self,
        code: Option<i32>,
        poll: impl FnOnce() -> Result<Vec<String>, String>,
    ) {
        self.detection_state.pending_start_seconds = None;
        self.detected_since = None;
        let start =
            code == Some(0) || (code == Some(11) && self.data.recordings.auto_record_start_enabled);
        if !start {
            self.suppress_auto_start();
            return;
        }
        let Ok(ids) = poll() else {
            self.suppress_auto_start();
            return;
        };
        let active = classify_running_bundle_ids(&ids, &self.data.recordings.ignored_apps);
        if let Some(found) = active.first().filter(|m| self.alert_bundle == m.bundle_id) {
            let title = format!(
                "{} Meeting — {}",
                found.display_name,
                Local::now().format("%b %d, %H:%M")
            );
            let teams = found.bundle_id.starts_with("com.microsoft.teams");
            if let Err(e) = self.start_recording_internal(Some(title), true, teams) {
                self.suppress_auto_start();
                self.alert_error = Some(e);
            }
        }
    }

    pub fn enable_meeting_alerts(&mut self) {
        self.show_meeting_alerts = cfg!(target_os = "macos")
            && std::env::current_exe()
                .is_ok_and(|exe| exe.with_file_name("meeting_alert").is_file());
    }

    fn suppress_auto_start(&mut self) {
        self.close_alert();
        self.auto_start_blocked = true;
        self.detected_since = None;
        self.detection_state.pending_start_seconds = None;
    }

    pub fn poll_meeting_detection_tick(&mut self, force: bool) {
        let (check_interval, start_delay, end_delay) =
            clamped_detection_timings(&self.data.recordings);
        self.detection_state.enabled = self.data.pro.meeting_detection_enabled;
        if !self.data.pro.meeting_detection_enabled {
            self.detection_state.running = false;
            self.detection_state.detected_apps.clear();
            self.detection_state.pending_start_seconds = None;
            self.detection_state.pending_end_seconds = None;
            self.detection_state.status_message =
                "Automatic meeting detection is disabled in Settings > Pro.".into();
            self.detected_since = None;
            self.absent_since = None;
            return;
        }
        if !force {
            if let Some(last) = self.last_detection_poll {
                if last.elapsed().as_secs() < check_interval as u64 {
                    return;
                }
            }
        }
        self.last_detection_poll = Some(Instant::now());
        self.detection_state.last_checked_at = Some(Local::now().format("%H:%M:%S").to_string());

        self.process_detection(
            poll_running_bundle_ids(),
            check_interval,
            start_delay,
            end_delay,
        );
    }

    fn process_detection(
        &mut self,
        bundles: Result<Vec<String>, String>,
        check_interval: u32,
        start_delay: u32,
        end_delay: u32,
    ) {
        match bundles {
            Ok(bundles) => {
                let matches =
                    classify_running_bundle_ids(&bundles, &self.data.recordings.ignored_apps);
                let app_names: Vec<String> = matches
                    .iter()
                    .map(|m| format!("{} ({})", m.display_name, m.bundle_id))
                    .collect();
                self.detection_state.running = true;
                self.detection_state.detected_apps = app_names.clone();

                if !matches.is_empty() {
                    self.absent_since = None;
                    self.detection_state.pending_end_seconds = None;
                    if self.auto_start_blocked && self.live_recorder.is_none() {
                        self.detection_state.status_message =
                            "Recording stopped. Auto-start paused until the meeting ends.".into();
                        return;
                    }
                    if self.show_meeting_alerts && self.live_recorder.is_none() {
                        let found = &matches[0];
                        if self.alert_bundle != found.bundle_id {
                            self.close_alert();
                            self.detected_since = None;
                        }
                        let delay = if self.data.recordings.auto_record_start_enabled {
                            start_delay
                        } else {
                            0
                        };
                        if self.meeting_alert.is_none() {
                            self.alert_bundle = found.bundle_id.clone();
                            self.detected_since = Some(Instant::now());
                            let child = std::env::current_exe().and_then(|exe| {
                                Command::new(exe.with_file_name("meeting_alert"))
                                    .arg(&found.display_name)
                                    .arg(delay.to_string())
                                    .spawn()
                            });
                            match child {
                                Ok(child) => self.meeting_alert = Some(child),
                                Err(e) => {
                                    self.suppress_auto_start();
                                    self.alert_error = Some(e.to_string());
                                    return;
                                }
                            }
                        }
                        let elapsed = self
                            .detected_since
                            .map_or(0, |t| t.elapsed().as_secs() as u32);
                        self.detection_state.pending_start_seconds =
                            (delay > 0).then(|| delay.saturating_sub(elapsed));
                        self.detection_state.status_message =
                            format!("{} is using the microphone", found.display_name);
                        return;
                    }
                    let since = *self.detected_since.get_or_insert_with(Instant::now);
                    let elapsed = since.elapsed().as_secs() as u32;
                    if self.live_recorder.is_none()
                        && self.data.recordings.auto_record_start_enabled
                    {
                        if elapsed >= start_delay {
                            let app_label = matches[0].display_name.clone();
                            let title = format!(
                                "{app_label} Meeting — {}",
                                Local::now().format("%b %d, %H:%M")
                            );
                            let teams = matches[0].bundle_id.starts_with("com.microsoft.teams");
                            match self.start_recording_internal(Some(title), true, teams) {
                                Ok((_, dev)) => {
                                    self.detection_state.pending_start_seconds = None;
                                    self.detection_state.status_message =
                                        format!("Auto-started recording for {app_label} on {dev}.");
                                }
                                Err(e) => {
                                    self.detection_state.status_message = format!(
                                        "Detected {app_label}, but auto-record failed to open mic: {e}"
                                    );
                                }
                            }
                        } else {
                            let rem = start_delay.saturating_sub(elapsed);
                            self.detection_state.pending_start_seconds = Some(rem);
                            self.detection_state.status_message = format!(
                                "Detected {} — auto-record starts in {}s (delay {}s, interval {}s).",
                                matches[0].display_name, rem, start_delay, check_interval
                            );
                        }
                    } else {
                        self.detection_state.pending_start_seconds = None;
                        self.detection_state.status_message = format!(
                            "Detected {} (check {}s, start delay {}s, end delay {}s).",
                            app_names.join(", "),
                            check_interval,
                            start_delay,
                            end_delay
                        );
                    }
                } else {
                    self.close_alert();
                    self.auto_start_blocked = false;
                    self.detected_since = None;
                    self.detection_state.pending_start_seconds = None;
                    if self.live_recorder.is_some()
                        && self.recording_was_auto_started
                        && self.data.recordings.auto_record_end_enabled
                    {
                        let since = *self.absent_since.get_or_insert_with(Instant::now);
                        let elapsed = since.elapsed().as_secs() as u32;
                        if elapsed >= end_delay {
                            let _ = self.handle_request(IpcRequest {
                                id: 0,
                                cmd: "stop_recording".into(),
                                payload: serde_json::json!({}),
                            });
                            // This stop followed a confirmed absence, so a new call may start.
                            self.auto_start_blocked = false;
                            self.absent_since = None;
                            self.detection_state.pending_end_seconds = None;
                            self.detection_state.status_message =
                                "The meeting ended. Recording stopped.".into();
                        } else {
                            let rem = end_delay.saturating_sub(elapsed);
                            self.detection_state.pending_end_seconds = Some(rem);
                            self.detection_state.status_message = format!(
                                "No meeting app detected — auto-stop in {}s (end delay {}s).",
                                rem, end_delay
                            );
                        }
                    } else {
                        self.absent_since = None;
                        self.detection_state.pending_end_seconds = None;
                        self.detection_state.status_message = format!(
                            "Monitoring microphone use ({} active apps checked, 0 meeting apps; interval {}s, start {}s, end {}s).",
                            bundles.len(),
                            check_interval,
                            start_delay,
                            end_delay
                        );
                    }
                }
            }
            Err(e) => {
                // Require continuous evidence across each countdown.
                self.close_alert();
                self.detected_since = None;
                self.absent_since = None;
                self.detection_state.pending_start_seconds = None;
                self.detection_state.pending_end_seconds = None;
                self.detection_state.detected_apps.clear();
                self.detection_state.running = false;
                self.detection_state.status_message =
                    format!("Automatic meeting detection unavailable: {e}");
            }
        }
    }

    /// Starts an audio import + transcription + diarization job on a tracked worker thread.
    /// If shutdown is requested before it finishes, `request_shutdown_and_drain` waits for it,
    /// merges the finished meeting & speaker profiles, and durably persists them to disk.
    pub fn start_tracked_import_job(&mut self, file_path: PathBuf) {
        self.drain_finished_bg_import();
        let rec_dir = PathBuf::from(&self.data.general.recordings_location);
        let data_dir = self.data_dir.clone();
        let tcfg = self.data.transcription.clone();
        let pro_cfg = self.data.pro.clone();
        let mut profiles = self.data.speaker_profiles.clone();
        let handle = std::thread::spawn(move || {
            let mut meeting = inspect_and_create_imported_meeting(
                &file_path,
                &rec_dir,
                &data_dir,
                &tcfg,
                pro_cfg.diarization_enabled,
            )?;
            let base_clause = meeting
                .transcription_note
                .clone()
                .unwrap_or_else(|| "Imported audio file".into());
            if pro_cfg.diarization_enabled && !meeting.segments.is_empty() {
                if let Some(ref ap) = meeting.audio_path {
                    match diarize_meeting_segments(
                        Path::new(ap),
                        &mut meeting.segments,
                        &mut profiles,
                        &pro_cfg,
                        &data_dir,
                    ) {
                        Ok((_, dnote)) => {
                            meeting.diarized = true;
                            meeting.transcription_note =
                                Some(compose_pipeline_note(&base_clause, true, Some(Ok(&dnote))));
                        }
                        Err(derr) => {
                            meeting.diarized = false;
                            meeting.transcription_note =
                                Some(compose_pipeline_note(&base_clause, true, Some(Err(&derr))));
                        }
                    }
                }
            } else {
                meeting.diarized = false;
                meeting.transcription_note = Some(compose_pipeline_note(
                    &base_clause,
                    pro_cfg.diarization_enabled,
                    None,
                ));
            }
            Ok((meeting, profiles))
        });
        self.pending_bg_import = Some(handle);
    }

    pub fn drain_finished_bg_import(&mut self) {
        if let Some(handle) = self.pending_bg_import.take() {
            if let Ok(Ok((mut meeting, updated_profiles))) = handle.join() {
                let mid = meeting.id.clone();
                if let Some(ref ap) = meeting.audio_path {
                    if let Some(ref srv) = self.audio_server {
                        srv.register_meeting_audio(&mid, PathBuf::from(ap));
                        meeting.audio_url = Some(srv.url_for(&mid));
                    }
                }
                self.data.speaker_profiles = updated_profiles;
                self.data.meetings.insert(0, meeting);
                self.data.selected_meeting_id = Some(mid);
                let _ = self.persist();
            }
        }
    }

    /// Called when the app is asked to quit (WindowEvent::CloseRequested, LoopDestroyed,
    /// `--ipc-stdio` EOF, or explicit `request_shutdown` IPC): waits for any running job
    /// to finish, persists its final state durably to disk, and only then returns.
    pub fn request_shutdown_and_drain(&mut self) {
        if self.live_recorder.is_some() {
            self.shutdown_requested.store(true, Ordering::SeqCst);
            self.handle_request(IpcRequest {
                id: 0,
                cmd: "stop_recording".into(),
                payload: serde_json::json!({}),
            });
        }
        self.shutdown_requested.store(true, Ordering::SeqCst);
        self.drain_finished_bg_import();
        let _ = self.persist();
    }

    pub fn handle_request(&mut self, req: IpcRequest) -> IpcResponse {
        let id = req.id;
        let p = req.payload;
        if let Some(track) = self.teams_capture.as_mut() {
            self.teams_interrupted = track.interrupted();
        }
        match req.cmd.as_str() {
            "bootstrap" => self.ok_resp(id, None, None),
            "refresh_audio_devices" => {
                refresh_audio_devices();
                self.ok_resp(id, None, None)
            }

            "set_ui_mode" => {
                let mode_str = p.get("mode").and_then(Value::as_str).unwrap_or("simple");
                self.data.ui_mode = if mode_str.eq_ignore_ascii_case("full") {
                    UiMode::Full
                } else {
                    UiMode::Simple
                };
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                let msg = match self.data.ui_mode {
                    UiMode::Full => {
                        "Full mode: Speaker Profiles, Templates, Integrations & API and Advanced settings are available"
                    }
                    UiMode::Simple => "Simple mode: Meetily Pro v1.11.2 layout",
                };
                self.ok_resp(id, Some(msg.to_string()), None)
            }

            "set_dark_mode" => {
                if let Some(v) = p.get("dark").and_then(Value::as_bool) {
                    self.data.dark_mode = v;
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                }
                self.ok_resp(id, None, None)
            }

            "set_onboarding" => {
                if let Some(v) = p.get("completed").and_then(Value::as_bool) {
                    self.data.onboarding_completed = v;
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                }
                self.ok_resp(id, None, None)
            }

            "select_meeting" => {
                self.data.selected_meeting_id =
                    p.get("id").and_then(Value::as_str).map(String::from);
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "create_meeting" => {
                let now = Local::now();
                let title = p
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("Meeting Notes — {}", now.format("%b %d, %H:%M")));
                let mid = format!("mtg-{}", now.format("%Y%m%d%H%M%S%3f"));
                let m = Meeting {
                    id: mid.clone(),
                    title,
                    created_at: now.format("%Y-%m-%d %H:%M").to_string(),
                    duration_seconds: None,
                    status: MeetingStatus::Completed,
                    engine_used: self.data.transcription.provider.clone(),
                    model_used: self.data.transcription.model.clone(),
                    audio_path: None,
                    audio_size_bytes: None,
                    audio_sample_rate: None,
                    audio_channels: None,
                    audio_bit_depth: None,
                    audio_codec: None,
                    audio_modified_at: None,
                    audio_url: None,
                    transcription_note: None,
                    diarized: self.data.pro.diarization_enabled,
                    segments: Vec::new(),
                    summary: None,
                };
                self.data.meetings.insert(0, m);
                self.data.selected_meeting_id = Some(mid.clone());
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(
                    id,
                    Some("Created new meeting note".into()),
                    Some(serde_json::json!({ "meeting_id": mid })),
                )
            }

            "start_recording" => match self.start_recording_internal(
                p.get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned),
                false,
                p.get("teams").and_then(Value::as_bool).unwrap_or(false),
            ) {
                Ok((mid, active_device)) => self.ok_resp(
                    id,
                    Some(format!(
                        "Microphone recording started on '{active_device}' (16 kHz mono WAV)"
                    )),
                    Some(serde_json::json!({
                        "meeting_id": mid,
                        "device": active_device
                    })),
                ),
                Err(e) => self.err_resp(id, e),
            },

            "poll_meeting_detection" => {
                self.poll_meeting_detection_tick(true);
                let msg = self.detection_state.status_message.clone();
                self.ok_resp(id, Some(msg), None)
            }

            "rename_live_source" => {
                let Some(index @ 0..=1) = p.get("index").and_then(Value::as_u64) else {
                    return self.err_resp(id, "Unknown source");
                };
                let name = p.get("name").and_then(Value::as_str).unwrap_or("").trim();
                if self.live_recorder.is_none()
                    || name.is_empty()
                    || name.chars().count() > 80
                    || name.contains(['\n', '\r'])
                {
                    return self.err_resp(
                        id,
                        "Enter a speaker name of 1–80 characters while recording",
                    );
                }
                self.live_names[index as usize] = name.into();
                self.ok_resp(id, None, None)
            }
            "pause_recording" => {
                let Some(rec) = self.live_recorder.as_ref() else {
                    return self.err_resp(id, "No active recording");
                };
                let paused = p.get("paused").and_then(Value::as_bool).unwrap_or(true);
                if let Some(track) = self.teams_capture.as_mut() {
                    if track.pause(paused).is_err() {
                        self.teams_interrupted = true;
                    }
                }
                if let Some(m) = self
                    .data
                    .meetings
                    .iter_mut()
                    .find(|m| Some(&m.id) == self.recording_meeting_id.as_ref())
                {
                    m.status = if paused {
                        MeetingStatus::Paused
                    } else {
                        MeetingStatus::Recording
                    };
                }
                rec.paused.store(paused, Ordering::SeqCst);
                if paused {
                    rec.level_bits.store(0, Ordering::Relaxed);
                }
                self.ok_resp(id, None, None)
            }

            "stop_recording" => {
                self.preview = None;
                let Some(recorder) = self.live_recorder.take() else {
                    return self.err_resp(id, "No active recording to stop");
                };
                // Manual Stop also wins during a temporary loss of input.
                if self.data.pro.meeting_detection_enabled {
                    self.suppress_auto_start();
                }
                let mid = self.recording_meeting_id.take();
                let mut teams = self.teams_capture.take();
                let mixed = teams.is_some();
                if let Some(track) = teams.as_mut() {
                    track.request_stop();
                }
                let result = recorder.stop();
                let complete = teams.as_mut().is_some_and(|t| t.stop());
                match result {
                    Ok((wav_path, mut dur, mut size)) => {
                        let split = mixed.then(|| {
                            crate::teams::decode_tracks(
                                &wav_path,
                                &self.data_dir,
                                &self.data.transcription,
                            )
                        });
                        let mut source = if let Some(track) = teams {
                            let note = track.finish(&wav_path, complete);
                            if let Ok(reader) = hound::WavReader::open(&wav_path) {
                                dur = reader.duration() as f64 / 16000.0;
                            }
                            size = std::fs::metadata(&wav_path)
                                .map(|m| m.len())
                                .unwrap_or(size);
                            note
                        } else {
                            "Microphone only".to_owned()
                        };

                        if let Some(ref m_id) = mid {
                            if let Some(ref srv) = self.audio_server {
                                srv.register_meeting_audio(m_id, wav_path.clone());
                            }
                            let audio_url = self.audio_server.as_ref().map(|s| s.url_for(m_id));
                            let tcfg = self.data.transcription.clone();
                            let local_label = if mixed {
                                "Unattributed".to_string()
                            } else {
                                self.data.pro.local_speaker_label.clone()
                            };
                            let mut remote = Vec::new();
                            let w_res = match split {
                                Some(Ok((report, channels))) => {
                                    remote = channels;
                                    Ok(report)
                                }
                                fallback => {
                                    if let Some(Err(reason)) = fallback {
                                        if reason != "No Teams signal" {
                                            source.push_str(&format!(". Separate decoding failed ({reason}). Transcribing playback audio"));
                                        }
                                    }
                                    transcribe_with_local_whisper(
                                        &wav_path,
                                        &self.data_dir,
                                        &tcfg.whisper_binary_path,
                                        &tcfg.whisper_models_dir,
                                        &tcfg.model,
                                        &tcfg.language,
                                    )
                                }
                            };
                            if let Some(m) = self.data.meetings.iter_mut().find(|m| &m.id == m_id) {
                                m.status = MeetingStatus::Completed;
                                m.duration_seconds = Some(dur);
                                m.audio_size_bytes = Some(size);
                                m.audio_url = audio_url;
                                match w_res {
                                    Ok(report) => {
                                        m.engine_used = format!("Local Whisper ({})", tcfg.model);
                                        let base_clause = if report.chunks.is_empty() {
                                            format!("{source}. No speech detected. Check the recording before generating a summary")
                                        } else {
                                            format!("{source}. {}", report.engine_note)
                                        };
                                        for (i, ch) in report.chunks.iter().enumerate() {
                                            m.segments.push(TranscriptSegment {
                                                id: (m.segments.len() as u64) + 1,
                                                timestamp: format_duration(ch.start_sec),
                                                audio_start_time: ch.start_sec,
                                                audio_end_time: ch.end_sec,
                                                speaker_key: if remote.get(i) == Some(&true) {
                                                    "SPEAKER_01"
                                                } else {
                                                    "SPEAKER_00"
                                                }
                                                .into(),
                                                speaker_name: match remote.get(i) {
                                                    Some(true) => self.live_names[1].clone(),
                                                    Some(false) => self.live_names[0].clone(),
                                                    None if !mixed
                                                        && self.live_names[0] != "You" =>
                                                    {
                                                        self.live_names[0].clone()
                                                    }
                                                    None => local_label.clone(),
                                                },
                                                text: apply_custom_words(&ch.text, &tcfg),
                                                confidence: ch.confidence,
                                                hand_edited_speaker: false,
                                            });
                                        }
                                        if !remote.is_empty() {
                                            m.diarized = false;
                                            m.transcription_note = Some(base_clause);
                                        } else if self.data.pro.diarization_enabled
                                            && !m.segments.is_empty()
                                        {
                                            match diarize_meeting_segments(
                                                &wav_path,
                                                &mut m.segments,
                                                &mut self.data.speaker_profiles,
                                                &self.data.pro,
                                                &self.data_dir,
                                            ) {
                                                Ok((_, dnote)) => {
                                                    m.diarized = true;
                                                    m.transcription_note =
                                                        Some(compose_pipeline_note(
                                                            &base_clause,
                                                            true,
                                                            Some(Ok(&dnote)),
                                                        ));
                                                }
                                                Err(derr) => {
                                                    m.diarized = false;
                                                    m.transcription_note =
                                                        Some(compose_pipeline_note(
                                                            &base_clause,
                                                            true,
                                                            Some(Err(&derr)),
                                                        ));
                                                }
                                            }
                                        } else {
                                            m.diarized = false;
                                            m.transcription_note = Some(compose_pipeline_note(
                                                &base_clause,
                                                self.data.pro.diarization_enabled,
                                                None,
                                            ));
                                        }
                                    }
                                    Err(err_msg) => {
                                        m.transcription_note = Some(format!("{source}. {err_msg}"));
                                    }
                                }
                            }
                        }
                        if !self.data.recordings.save_audio_recordings {
                            if let Some(m) = self
                                .data
                                .meetings
                                .iter_mut()
                                .find(|m| Some(&m.id) == mid.as_ref())
                            {
                                if fs::remove_file(&wav_path).is_ok() {
                                    m.audio_path = None;
                                    m.audio_url = None;
                                    m.audio_size_bytes = None;
                                    if let Some(server) = &self.audio_server {
                                        if let Ok(mut map) = server.file_map.lock() {
                                            map.remove(&m.id);
                                        }
                                    }
                                } else {
                                    m.transcription_note = Some(format!(
                                        "{source}. Could not remove the temporary WAV."
                                    ));
                                }
                            }
                        }
                        post_notification_if_enabled(
                            &self.data,
                            "recording_stopped",
                            "Meetily Pro",
                            &format!("Recording stopped ({dur:.1}s)."),
                        );
                        let _ = self.persist();
                        if self.data.summary.auto_summary
                            && !self.shutdown_requested.load(Ordering::SeqCst)
                        {
                            if let Some(mid) = mid.filter(|mid| {
                                self.data
                                    .meetings
                                    .iter()
                                    .any(|m| m.id == *mid && !m.segments.is_empty())
                            }) {
                                let mut response = self.handle_request(IpcRequest {
                                    id,
                                    cmd: "generate_summary".into(),
                                    payload: serde_json::json!({"meeting_id":mid}),
                                });
                                response.message = Some(format!(
                                    "{source}. {}",
                                    response.message.unwrap_or_default()
                                ));
                                return response;
                            }
                        }
                        if !self.data.recordings.save_audio_recordings {
                            return self.ok_resp(
                                id,
                                Some(format!(
                                    "{source}. Recording stopped. Audio storage disabled."
                                )),
                                None,
                            );
                        }
                        self.ok_resp(
                            id,
                            Some(format!(
                                "{source}. Saved playable WAV ({:.1}s, {size} bytes)",
                                dur
                            )),
                            None,
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "poll_recording_level" => self.ok_resp(id, None, None),

            "rename_meeting" => {
                let Some(mid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting id");
                };
                let title = p
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if title.is_empty() {
                    return self.err_resp(id, "Meeting title cannot be empty");
                }
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    m.title = title;
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(id, None, None);
                }
                self.err_resp(id, "Meeting not found")
            }

            "delete_meeting" => {
                let Some(mid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting id");
                };
                let before = self.data.meetings.len();
                self.data.meetings.retain(|m| m.id != mid);
                if self.data.meetings.len() == before {
                    return self.err_resp(id, "Meeting not found");
                }
                if self.data.selected_meeting_id.as_deref() == Some(mid) {
                    self.data.selected_meeting_id =
                        self.data.meetings.first().map(|m| m.id.clone());
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some("Meeting deleted".into()), None)
            }

            "add_transcript_segment" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                let raw_text = p.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if raw_text.is_empty() {
                    return self.err_resp(id, "Transcript text cannot be empty");
                }
                let speaker = p
                    .get("speaker_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&self.data.pro.local_speaker_label)
                    .to_string();
                let processed = apply_custom_words(raw_text, &self.data.transcription);
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    let next_id = m.segments.iter().map(|s| s.id).max().unwrap_or(0) + 1;
                    let start = m
                        .segments
                        .last()
                        .map(|s| s.audio_end_time + 1.0)
                        .unwrap_or(0.0);
                    m.segments.push(TranscriptSegment {
                        id: next_id,
                        timestamp: format_duration(start),
                        audio_start_time: start,
                        audio_end_time: start + 10.0,
                        speaker_key: format!("SPEAKER_{:02}", (next_id - 1) % 6),
                        speaker_name: speaker,
                        text: processed,
                        confidence: 1.0,
                        hand_edited_speaker: true,
                    });
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(id, Some("Added transcript segment".into()), None);
                }
                self.err_resp(id, "Meeting not found")
            }

            "update_transcript_segment" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                let Some(seg_id) = p.get("segment_id").and_then(Value::as_u64) else {
                    return self.err_resp(id, "Missing segment_id");
                };
                let text = p
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    if let Some(seg) = m.segments.iter_mut().find(|s| s.id == seg_id) {
                        seg.text = text;
                        if let Err(e) = self.persist() {
                            return self.err_resp(id, e);
                        }
                        return self.ok_resp(id, None, None);
                    }
                }
                self.err_resp(id, "Segment not found")
            }

            "review_speakers" => {
                let Some(m) = self
                    .data
                    .meetings
                    .iter_mut()
                    .find(|m| Some(m.id.as_str()) == p["meeting_id"].as_str())
                else {
                    return self.err_resp(id, "Meeting not found");
                };
                let mut edited = m.segments.clone();
                if let Some(n) = p["count"].as_u64() {
                    if !(1..=32).contains(&n) {
                        return self.err_resp(id, "Choose 1 to 32 speakers");
                    }
                    let Some(wav) = m.audio_path.as_deref() else {
                        return self.err_resp(id, "Saved audio required");
                    };
                    let mut cfg = self.data.pro.clone();
                    cfg.auto_match_profiles = false;
                    for s in &mut edited {
                        s.hand_edited_speaker = false;
                    }
                    match crate::diarize::diarize_with_count(
                        Path::new(wav),
                        &mut edited,
                        &mut vec![],
                        &cfg,
                        &self.data_dir,
                        n as usize,
                    ) {
                        Ok(_) => {
                            m.diarized = true;
                        }
                        Err(e) => return self.err_resp(id, e),
                    }
                } else if let Some(map) = p["names"].as_object() {
                    for s in &mut edited {
                        if let Some(name) = map
                            .get(&s.speaker_name)
                            .and_then(Value::as_str)
                            .map(str::trim)
                        {
                            if name.is_empty()
                                || name.chars().count() > 80
                                || name.contains(['\n', '\r'])
                            {
                                return self
                                    .err_resp(id, "Enter a speaker name of 1–80 characters");
                            }
                            if name != s.speaker_name {
                                if let Some(other) =
                                    m.segments.iter().find(|row| row.speaker_name == name)
                                {
                                    s.speaker_key = other.speaker_key.clone();
                                }
                                s.speaker_name = name.into();
                                s.hand_edited_speaker = true;
                            }
                        }
                    }
                } else {
                    return self.err_resp(id, "Specify speaker names or a count");
                }
                m.segments = edited;
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(
                    id,
                    Some("Speakers updated. Regenerate the summary to include new names.".into()),
                    None,
                )
            }
            "assign_segment_speaker" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                let Some(seg_id) = p.get("segment_id").and_then(Value::as_u64) else {
                    return self.err_resp(id, "Missing segment_id");
                };
                let speaker_name = p
                    .get("speaker_name")
                    .and_then(Value::as_str)
                    .map(String::from);
                let apply_to_all = p
                    .get("apply_to_all")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let profiles = self.data.speaker_profiles.clone();
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    let old_speaker_info = m
                        .segments
                        .iter()
                        .find(|s| s.id == seg_id)
                        .map(|s| (s.speaker_key.clone(), s.speaker_name.clone()));
                    let Some((prev_key, prev_name)) = old_speaker_info else {
                        return self.err_resp(id, "Segment not found");
                    };
                    let (new_key, new_name) = if let Some(name) = speaker_name {
                        let key = profiles
                            .iter()
                            .find(|pr| pr.display_name == name)
                            .map(|pr| pr.speaker_key.clone())
                            .unwrap_or_else(|| prev_key.clone());
                        (key, name)
                    } else if !profiles.is_empty() {
                        let cur = profiles
                            .iter()
                            .position(|pr| pr.display_name == prev_name)
                            .unwrap_or(0);
                        let next = &profiles[(cur + 1) % profiles.len()];
                        (next.speaker_key.clone(), next.display_name.clone())
                    } else {
                        ("SPEAKER_00".into(), "Host".into())
                    };

                    let mut updated_count = 0usize;
                    for seg in &mut m.segments {
                        if seg.id == seg_id || (apply_to_all && seg.speaker_name == prev_name) {
                            seg.speaker_key = new_key.clone();
                            seg.speaker_name = new_name.clone();
                            seg.hand_edited_speaker = true;
                            updated_count += 1;
                        }
                    }
                    // Rename the matching stored speaker profile so its 256-dim embedding carries the new name
                    if let Some(prof) = self
                        .data
                        .speaker_profiles
                        .iter_mut()
                        .find(|pr| pr.speaker_key == prev_key || pr.display_name == prev_name)
                    {
                        prof.display_name = new_name.clone();
                    }
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(
                        id,
                        Some(format!(
                            "Assigned {updated_count} segment(s) to {new_name} (preserved on re-transcribe)"
                        )),
                        None,
                    );
                }
                self.err_resp(id, "Meeting not found")
            }

            "generate_summary" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                if let Some(tid) = p.get("template_id").and_then(Value::as_str) {
                    self.data.selected_template_id = tid.to_string();
                }
                if let Some(lang) = p.get("language").and_then(Value::as_str) {
                    self.data.summary.summary_language = lang.to_string();
                }
                if let Some(cp) = p.get("custom_prompt").and_then(Value::as_str) {
                    self.data.summary.custom_prompt = cp.to_string();
                }
                let use_deterministic = p
                    .get("use_deterministic_fallback")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let Some(tpl) = self
                    .data
                    .templates
                    .iter()
                    .find(|t| t.id == self.data.selected_template_id)
                    .cloned()
                else {
                    return self.err_resp(id, "Selected template not found");
                };
                let sum_cfg = self.data.summary.clone();
                let api_key = self
                    .secrets
                    .provider_api_keys
                    .get(&sum_cfg.provider)
                    .cloned()
                    .or_else(|| self.secrets.summary_api_key.clone());
                self.summary_cancel_flag.store(false, Ordering::SeqCst);

                let Some(meeting_snapshot) =
                    self.data.meetings.iter().find(|m| m.id == mid).cloned()
                else {
                    return self.err_resp(id, "Meeting not found");
                };

                if meeting_snapshot
                    .segments
                    .iter()
                    .all(|s| matches!(s.text.trim(), "" | "[BLANK_AUDIO]"))
                {
                    return self.err_resp(id, "No transcript. Select an installed Local Whisper model in Settings > Transcription, then use Transcript > Re-transcribe.");
                }
                if crate::llm::repetitive_audio(&meeting_snapshot) {
                    return self.err_resp(id, "The transcript mostly repeats the same phrases. Check playback or re-transcribe with another model before summarizing.");
                }
                let result = if use_deterministic {
                    Ok(generate_template_summary(&meeting_snapshot, &tpl, &sum_cfg))
                } else if sum_cfg.provider == "Built-in AI (Local LLM)"
                    || sum_cfg.provider == "Built-in AI"
                {
                    generate_local_llm_summary(
                        &meeting_snapshot,
                        &tpl,
                        &sum_cfg,
                        Some(&self.summary_cancel_flag),
                    )
                } else {
                    generate_hosted_summary(&meeting_snapshot, &tpl, &sum_cfg, api_key.as_deref())
                };

                match result {
                    Ok(rec) => {
                        let label = if rec.is_deterministic_local {
                            format!("Generated Deterministic Local Summary using '{}'", tpl.name)
                        } else {
                            format!(
                                "Generated {} summary ({}) using '{}'",
                                rec.generation_source, rec.model, tpl.name
                            )
                        };
                        if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                            m.summary = Some(rec);
                        }
                        if let Err(e) = self.persist() {
                            return self.err_resp(id, e);
                        }
                        self.ok_resp(id, Some(label), None)
                    }
                    Err(e) => {
                        let safe_err = sanitize_log_text(&e, &self.secrets);
                        self.err_resp(id, safe_err)
                    }
                }
            }

            "update_summary_markdown" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                let md = p.get("markdown").and_then(Value::as_str).unwrap_or("");
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    if let Some(sum) = &mut m.summary {
                        sum.markdown = md.to_string();
                        if let Err(e) = self.persist() {
                            return self.err_resp(id, e);
                        }
                        return self.ok_resp(id, None, None);
                    }
                }
                self.err_resp(id, "Summary not found")
            }

            "export_meeting" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                let format = p.get("format").and_then(Value::as_str).unwrap_or("md");
                let export_dir =
                    PathBuf::from(&self.data.general.recordings_location).join("exports");
                let Some(m) = self.data.meetings.iter().find(|m| m.id == mid).cloned() else {
                    return self.err_resp(id, "Meeting not found");
                };
                match export_meeting_to_dir(&m, format, &export_dir) {
                    Ok(path) => {
                        let size_bytes = fs::metadata(&path).map(|md| md.len()).unwrap_or(0);
                        self.ok_resp(
                            id,
                            Some(format!(
                                "Exported {} ({} bytes) to {}",
                                format.to_uppercase(),
                                size_bytes,
                                path.display()
                            )),
                            Some(serde_json::json!({
                                "path": path.to_string_lossy(),
                                "format": format,
                                "size_bytes": size_bytes
                            })),
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "copy_to_clipboard" => {
                let text = p.get("text").and_then(Value::as_str).unwrap_or("");
                match copy_to_system_clipboard(text) {
                    Ok(()) => self.ok_resp(id, Some("Copied to clipboard".into()), None),
                    Err(e) => self.err_resp(id, e),
                }
            }

            "import_audio_file" => {
                let chosen: Option<PathBuf> =
                    if let Some(explicit) = p.get("path").and_then(Value::as_str) {
                        Some(PathBuf::from(explicit))
                    } else if p.get("retry").and_then(Value::as_bool).unwrap_or(false) {
                        self.last_import_path.as_ref().map(PathBuf::from)
                    } else {
                        rfd::FileDialog::new()
                            .add_filter(
                                "Audio & Video",
                                &[
                                    "wav", "mp3", "m4a", "flac", "aiff", "ogg", "mp4", "mov",
                                    "mkv", "webm",
                                ],
                            )
                            .pick_file()
                    };
                let Some(file_path) = chosen else {
                    return self.ok_resp(id, Some("Import cancelled".into()), None);
                };
                self.last_import_path = Some(file_path.to_string_lossy().to_string());

                let job_id = format!("job-imp-{}", Local::now().format("%H%M%S%3f"));
                let fname = file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .to_string();

                let cancel_immediately = p
                    .get("simulate_cancel")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if cancel_immediately {
                    self.active_job = Some(ActiveJobState {
                        id: job_id,
                        kind: "import".into(),
                        label: format!("Importing {fname}"),
                        stage: "Cancelled by user".into(),
                        progress: 35,
                        cancelled: true,
                        completed: false,
                        error: None,
                    });
                    return self.ok_resp(id, Some("Import cancelled".into()), None);
                }

                let rec_dir = PathBuf::from(&self.data.general.recordings_location);
                match inspect_and_create_imported_meeting(
                    &file_path,
                    &rec_dir,
                    &self.data_dir,
                    &self.data.transcription,
                    self.data.pro.diarization_enabled,
                ) {
                    Ok(mut meeting) => {
                        let mid = meeting.id.clone();
                        let size = meeting.audio_size_bytes.unwrap_or(0);
                        let base_clause = meeting
                            .transcription_note
                            .take()
                            .unwrap_or_else(|| "Imported audio file".into());
                        if self.data.pro.diarization_enabled && !meeting.segments.is_empty() {
                            if let Some(ref ap) = meeting.audio_path {
                                match diarize_meeting_segments(
                                    Path::new(ap),
                                    &mut meeting.segments,
                                    &mut self.data.speaker_profiles,
                                    &self.data.pro,
                                    &self.data_dir,
                                ) {
                                    Ok((_, dnote)) => {
                                        meeting.diarized = true;
                                        meeting.transcription_note = Some(compose_pipeline_note(
                                            &base_clause,
                                            true,
                                            Some(Ok(&dnote)),
                                        ));
                                    }
                                    Err(derr) => {
                                        meeting.diarized = false;
                                        meeting.transcription_note = Some(compose_pipeline_note(
                                            &base_clause,
                                            true,
                                            Some(Err(&derr)),
                                        ));
                                    }
                                }
                            } else {
                                meeting.diarized = false;
                                meeting.transcription_note = Some(compose_pipeline_note(
                                    &base_clause,
                                    true,
                                    Some(Err("no audio file attached")),
                                ));
                            }
                        } else {
                            meeting.diarized = false;
                            meeting.transcription_note = Some(compose_pipeline_note(
                                &base_clause,
                                self.data.pro.diarization_enabled,
                                None,
                            ));
                        }
                        let seg_count = meeting.segments.len();
                        if let Some(ref ap) = meeting.audio_path {
                            if let Some(ref srv) = self.audio_server {
                                srv.register_meeting_audio(&mid, PathBuf::from(ap));
                                meeting.audio_url = Some(srv.url_for(&mid));
                            }
                        }
                        let note = meeting
                            .transcription_note
                            .clone()
                            .unwrap_or_else(|| "Imported audio file".into());
                        self.data.meetings.insert(0, meeting);
                        self.data.selected_meeting_id = Some(mid.clone());
                        // Persist to disk BEFORE reporting the job as finished
                        if let Err(e) = self.persist() {
                            return self.err_resp(id, e);
                        }
                        self.active_job = Some(ActiveJobState {
                            id: job_id,
                            kind: "import".into(),
                            label: format!("Imported {fname}"),
                            stage: format!("{seg_count} segment(s) • {note}"),
                            progress: 100,
                            cancelled: false,
                            completed: true,
                            error: None,
                        });
                        let _ = probe_audio_metadata(&file_path);
                        self.ok_resp(
                            id,
                            Some(format!(
                                "Imported {fname} ({size} bytes, {seg_count} segment(s))"
                            )),
                            Some(serde_json::json!({ "meeting_id": mid })),
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "import_audio_async" => {
                let Some(path_str) = p.get("path").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing path");
                };
                self.start_tracked_import_job(PathBuf::from(path_str));
                self.ok_resp(
                    id,
                    Some("Started tracked background import job".into()),
                    None,
                )
            }

            "request_shutdown" => {
                self.request_shutdown_and_drain();
                self.ok_resp(
                    id,
                    Some("All jobs drained and persisted before shutdown".into()),
                    None,
                )
            }

            "cancel_job" => {
                self.summary_cancel_flag.store(true, Ordering::SeqCst);
                if let Some(job) = &mut self.active_job {
                    job.cancelled = true;
                    job.stage = "Cancelled".into();
                }
                self.active_job = None;
                self.ok_resp(id, Some("Job cancelled".into()), None)
            }

            "retranscribe_meeting" => {
                let Some(mid) = p.get("meeting_id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing meeting_id");
                };
                let prov = self.data.transcription.provider.clone();
                let model = self.data.transcription.model.clone();
                let preserve = self.data.pro.preserve_hand_labels_on_retranscribe;
                let tcfg = self.data.transcription.clone();
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    if m.segments.is_empty() && prov == "Local Whisper" {
                        let Some(path) = m
                            .audio_path
                            .as_deref()
                            .map(Path::new)
                            .filter(|p| p.is_file())
                        else {
                            return self.err_resp(id, "No saved audio available for transcription");
                        };
                        let report = match transcribe_with_local_whisper(
                            path,
                            &self.data_dir,
                            &tcfg.whisper_binary_path,
                            &tcfg.whisper_models_dir,
                            &model,
                            &tcfg.language,
                        ) {
                            Ok(report) => report,
                            Err(error) => return self.err_resp(id, error),
                        };
                        m.segments = report
                            .chunks
                            .into_iter()
                            .filter(|ch| !ch.text.trim().is_empty())
                            .enumerate()
                            .map(|(i, ch)| TranscriptSegment {
                                id: i as u64 + 1,
                                timestamp: format_duration(ch.start_sec),
                                audio_start_time: ch.start_sec,
                                audio_end_time: ch.end_sec,
                                speaker_key: "SPEAKER_00".into(),
                                speaker_name: "Speaker 1".into(),
                                text: ch.text,
                                confidence: ch.confidence,
                                hand_edited_speaker: false,
                            })
                            .collect();
                        if m.segments.is_empty() {
                            return self
                                .err_resp(id, "Whisper detected no speech in this recording");
                        }
                    }
                    apply_retranscription(m, &prov, &model, preserve, &tcfg);
                    let base_clause = format!("Re-transcribed with {prov} ({model})");
                    if self.data.pro.diarization_enabled && !m.segments.is_empty() {
                        if let Some(ref ap) = m.audio_path {
                            let ap_path = PathBuf::from(ap);
                            if ap_path.is_file() {
                                match diarize_meeting_segments(
                                    &ap_path,
                                    &mut m.segments,
                                    &mut self.data.speaker_profiles,
                                    &self.data.pro,
                                    &self.data_dir,
                                ) {
                                    Ok((_, dnote)) => {
                                        m.diarized = true;
                                        m.transcription_note = Some(compose_pipeline_note(
                                            &base_clause,
                                            true,
                                            Some(Ok(&dnote)),
                                        ));
                                    }
                                    Err(derr) => {
                                        m.diarized = false;
                                        m.transcription_note = Some(compose_pipeline_note(
                                            &base_clause,
                                            true,
                                            Some(Err(&derr)),
                                        ));
                                    }
                                }
                            } else {
                                m.diarized = false;
                                m.transcription_note = Some(compose_pipeline_note(
                                    &base_clause,
                                    true,
                                    Some(Err("audio file missing on disk")),
                                ));
                            }
                        } else {
                            m.diarized = false;
                            m.transcription_note = Some(compose_pipeline_note(
                                &base_clause,
                                true,
                                Some(Err("no audio file attached")),
                            ));
                        }
                    } else {
                        m.diarized = false;
                        m.transcription_note = Some(compose_pipeline_note(
                            &base_clause,
                            self.data.pro.diarization_enabled,
                            None,
                        ));
                    }
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(
                        id,
                        Some(format!(
                            "Re-transcribed with {model} (custom words applied; hand-edited speakers {})",
                            if preserve { "preserved" } else { "reset" }
                        )),
                        None,
                    );
                }
                self.err_resp(id, "Meeting not found")
            }

            "update_general" => {
                if let Some(v) = p.get("notifications_enabled").and_then(Value::as_bool) {
                    self.data.general.notifications_enabled = v;
                }
                if let Some(days) = p.get("auto_delete_days") {
                    self.data.general.auto_delete_days = match days.as_u64() {
                        Some(d @ (7 | 30 | 90)) => Some(d as u32),
                        None if days.is_null() => None,
                        _ => return self.err_resp(id, "Choose Never, 7, 30 or 90 days"),
                    };
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "open_recordings_folder" => {
                let dir = PathBuf::from(&self.data.general.recordings_location);
                let _ = fs::create_dir_all(&dir);
                #[cfg(target_os = "macos")]
                {
                    let _ = Command::new("open").arg(&dir).spawn();
                }
                self.ok_resp(id, Some(format!("Opened {}", dir.display())), None)
            }

            "change_recordings_location" => {
                let chosen: Option<PathBuf> =
                    if let Some(explicit) = p.get("path").and_then(Value::as_str) {
                        Some(PathBuf::from(explicit))
                    } else {
                        rfd::FileDialog::new().pick_folder()
                    };
                if let Some(dir) = chosen {
                    let _ = fs::create_dir_all(&dir);
                    self.data.general.recordings_location = dir.to_string_lossy().to_string();
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(
                        id,
                        Some(format!("Recordings folder changed to {}", dir.display())),
                        None,
                    );
                }
                self.ok_resp(id, None, None)
            }

            "copy_recordings_to" => {
                let chosen: Option<PathBuf> =
                    if let Some(explicit) = p.get("path").and_then(Value::as_str) {
                        Some(PathBuf::from(explicit))
                    } else {
                        rfd::FileDialog::new().pick_folder()
                    };
                let Some(dest) = chosen else {
                    return self.ok_resp(id, None, None);
                };
                let src = PathBuf::from(&self.data.general.recordings_location);
                let mut copied = 0usize;
                if let Ok(entries) = fs::read_dir(&src) {
                    let _ = fs::create_dir_all(&dest);
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() {
                            if let Some(name) = p.file_name() {
                                if fs::copy(&p, dest.join(name)).is_ok() {
                                    copied += 1;
                                }
                            }
                        }
                    }
                }
                self.ok_resp(
                    id,
                    Some(format!("Copied {copied} file(s) to {}", dest.display())),
                    None,
                )
            }

            "delete_all_recordings" => {
                let src = PathBuf::from(&self.data.general.recordings_location);
                let mut removed = 0usize;
                if let Ok(entries) = fs::read_dir(&src) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() && fs::remove_file(&p).is_ok() {
                            removed += 1;
                        }
                    }
                }
                self.ok_resp(
                    id,
                    Some(format!("Deleted {removed} recording file(s)")),
                    None,
                )
            }

            "update_recordings" => {
                if let Some(v) = p.get("floating_pill_enabled").and_then(Value::as_bool) {
                    self.data.recordings.floating_pill_enabled = v;
                }
                if let Some(v) = p.get("floating_vertical").and_then(Value::as_str) {
                    self.data.recordings.floating_vertical = v.to_string();
                }
                if let Some(v) = p.get("floating_horizontal").and_then(Value::as_str) {
                    self.data.recordings.floating_horizontal = v.to_string();
                }
                if let Some(v) = p.get("custom_shortcut").and_then(Value::as_str) {
                    self.data.recordings.custom_shortcut = v.to_string();
                }
                if let Some(v) = p.get("auto_record_start_enabled").and_then(Value::as_bool) {
                    self.data.recordings.auto_record_start_enabled = v;
                    if v {
                        self.data.pro.meeting_detection_enabled = true;
                    }
                }
                if let Some(v) = p
                    .get("auto_record_start_delay_seconds")
                    .and_then(Value::as_u64)
                {
                    self.data.recordings.auto_record_start_delay_seconds = v as u32;
                }
                if let Some(v) = p.get("auto_record_end_enabled").and_then(Value::as_bool) {
                    self.data.recordings.auto_record_end_enabled = v;
                    if v {
                        self.data.pro.meeting_detection_enabled = true;
                    }
                }
                if let Some(v) = p
                    .get("auto_record_end_delay_seconds")
                    .and_then(Value::as_u64)
                {
                    self.data.recordings.auto_record_end_delay_seconds = v as u32;
                }
                if let Some(v) = p.get("check_interval_seconds").and_then(Value::as_u64) {
                    self.data.recordings.check_interval_seconds = v as u32;
                }
                if let Some(v) = p.get("ignored_apps").and_then(Value::as_str) {
                    self.data.recordings.ignored_apps = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                if let Some(v) = p.get("save_audio_recordings").and_then(Value::as_bool) {
                    self.data.recordings.save_audio_recordings = v;
                }
                if let Some(v) = p
                    .get("recording_start_notification")
                    .and_then(Value::as_bool)
                {
                    self.data.recordings.recording_start_notification = v;
                }
                if let Some(v) = p.get("default_mic_device").and_then(Value::as_str) {
                    self.data.recordings.default_mic_device = if v.is_empty() {
                        "System Default Microphone".into()
                    } else {
                        v.to_string()
                    };
                }
                if let Some(v) = p.get("teams_on_manual_start").and_then(Value::as_bool) {
                    self.data.recordings.teams_on_manual_start = v;
                }
                if let Some(v) = p.get("default_system_device").and_then(Value::as_str) {
                    self.data.recordings.default_system_device = v.to_string();
                }
                self.data.recordings.clamp_auto_record_delays();
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "update_transcription" => {
                if let Some(v) = p.get("provider").and_then(Value::as_str) {
                    self.data.transcription.provider = v.to_string();
                }
                if let Some(v) = p.get("model").and_then(Value::as_str) {
                    self.data.transcription.model = v.to_string();
                }
                if let Some(v) = p.get("model_tier").and_then(Value::as_str) {
                    self.data.transcription.model_tier = v.to_string();
                }
                if let Some(v) = p.get("whisper_binary_path").and_then(Value::as_str) {
                    self.data.transcription.whisper_binary_path = v.trim().to_string();
                }
                if let Some(v) = p.get("whisper_models_dir").and_then(Value::as_str) {
                    self.data.transcription.whisper_models_dir = v.trim().to_string();
                }
                if let Some(v) = p.get("custom_endpoint").and_then(Value::as_str) {
                    self.data.transcription.custom_endpoint = v.to_string();
                }
                if let Some(v) = p.get("language").and_then(Value::as_str) {
                    self.data.transcription.language = v.to_string();
                }
                if let Some(v) = p.get("api_key").and_then(Value::as_str) {
                    let trimmed = v.trim();
                    self.secrets.transcription_api_key = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    };
                }
                if let Some(v) = p.get("vad_sample_rate").and_then(Value::as_u64) {
                    self.data.transcription.vad_sample_rate = if v == 8000 { 8000 } else { 16000 };
                }
                if let Some(v) = p.get("vad_pre_roll_ms").and_then(Value::as_u64) {
                    self.data.transcription.vad_pre_roll_ms = (v as u32).clamp(50, 2000);
                }
                if let Some(v) = p.get("vad_redemption_ms").and_then(Value::as_u64) {
                    self.data.transcription.vad_redemption_ms = (v as u32).clamp(100, 3000);
                }
                if let Some(v) = p.get("vad_threshold").and_then(Value::as_f64) {
                    self.data.transcription.vad_threshold = (v as f32).clamp(0.1, 0.95);
                }
                if let Some(v) = p.get("loudness_target_lufs").and_then(Value::as_f64) {
                    self.data.transcription.loudness_target_lufs = (v as f32).clamp(-36.0, -12.0);
                }
                if let Some(v) = p.get("aec_enabled").and_then(Value::as_bool) {
                    self.data.transcription.aec_enabled = v;
                }
                if let Some(v) = p.get("noise_suppression").and_then(Value::as_bool) {
                    self.data.transcription.noise_suppression = v;
                }
                if let Some(v) = p.get("loudness_normalizer").and_then(Value::as_bool) {
                    self.data.transcription.loudness_normalizer = v;
                }
                if let Some(v) = p.get("true_peak_limiter").and_then(Value::as_bool) {
                    self.data.transcription.true_peak_limiter = v;
                }
                if let Some(v) = p.get("custom_words_enabled").and_then(Value::as_bool) {
                    self.data.transcription.custom_words_enabled = v;
                }
                if let Some(v) = p.get("custom_words_threshold").and_then(Value::as_f64) {
                    self.data.transcription.custom_words_threshold = (v as f32).clamp(0.0, 0.8);
                }
                if let Some(v) = p.get("initial_prompt").and_then(Value::as_str) {
                    self.data.transcription.initial_prompt = v.to_string();
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "download_whisper_model" => {
                let model_name = p
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.data.transcription.model)
                    .to_string();
                let models_dir = PathBuf::from(&self.data.transcription.whisper_models_dir);
                match download_ggml_model(&models_dir, &model_name) {
                    Ok((path, size)) => {
                        self.data.transcription.model = model_name.clone();
                        self.active_job = Some(ActiveJobState {
                            id: format!("job-dl-{}", Local::now().format("%H%M%S")),
                            kind: "download".into(),
                            label: format!("Downloaded {model_name}"),
                            stage: format!(
                                "Verified GGML header ({:.1} MB) at {}",
                                size as f64 / (1024.0 * 1024.0),
                                path.display()
                            ),
                            progress: 100,
                            cancelled: false,
                            completed: true,
                            error: None,
                        });
                        let _ = self.persist();
                        self.ok_resp(
                            id,
                            Some(format!(
                                "Downloaded and verified {model_name} ({:.1} MB)",
                                size as f64 / (1024.0 * 1024.0)
                            )),
                            None,
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "add_custom_word" => {
                let term = p.get("term").and_then(Value::as_str).unwrap_or("").trim();
                let replacement = p
                    .get("replacement")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if term.is_empty() || replacement.is_empty() {
                    return self.err_resp(id, "Both term and replacement are required");
                }
                let case_sensitive = p
                    .get("case_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.data.transcription.custom_words.push(CustomWord {
                    term: term.to_string(),
                    replacement: replacement.to_string(),
                    case_sensitive,
                });
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some("Added custom word".into()), None)
            }

            "delete_custom_word" => {
                let Some(idx) = p.get("index").and_then(Value::as_u64) else {
                    return self.err_resp(id, "Missing index");
                };
                if (idx as usize) < self.data.transcription.custom_words.len() {
                    self.data.transcription.custom_words.remove(idx as usize);
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                }
                self.ok_resp(id, None, None)
            }

            "update_summary_config" => {
                let mut probe_ollama = false;
                if let Some(v) = p.get("auto_summary").and_then(Value::as_bool) {
                    self.data.summary.auto_summary = v;
                }
                if let Some(v) = p.get("summary_language").and_then(Value::as_str) {
                    self.data.summary.summary_language = v.to_string();
                }
                if let Some(v) = p.get("provider").and_then(Value::as_str) {
                    self.data.summary.provider = v.to_string();
                    if v == "Ollama" {
                        probe_ollama = true;
                    }
                }
                if let Some(v) = p.get("model").and_then(Value::as_str) {
                    self.data.summary.model = v.to_string();
                }
                if let Some(v) = p.get("light_model").and_then(Value::as_str) {
                    self.data.summary.light_model = v.to_string();
                }
                if let Some(arr) = p.get("quick_languages").and_then(Value::as_array) {
                    self.data.summary.quick_languages = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .take(5)
                        .collect();
                }
                if let Some(v) = p.get("llama_binary_path").and_then(Value::as_str) {
                    self.data.summary.llama_binary_path = v.trim().to_string();
                }
                if let Some(v) = p.get("llama_models_dir").and_then(Value::as_str) {
                    self.data.summary.llama_models_dir = v.trim().to_string();
                }
                if let Some(v) = p.get("cancel_drain_timeout_secs").and_then(Value::as_u64) {
                    self.data.summary.cancel_drain_timeout_secs = (v as u32).clamp(5, 300);
                }
                if let Some(v) = p.get("ollama_endpoint").and_then(Value::as_str) {
                    self.data.summary.ollama_endpoint = v.to_string();
                    probe_ollama = true;
                }
                if let Some(v) = p.get("custom_endpoint").and_then(Value::as_str) {
                    self.data.summary.custom_endpoint = v.to_string();
                }
                if let Some(v) = p.get("custom_prompt").and_then(Value::as_str) {
                    self.data.summary.custom_prompt = v.to_string();
                }
                if let Some(v) = p.get("selected_template_id").and_then(Value::as_str) {
                    self.data.selected_template_id = v.to_string();
                }
                if let Some(v) = p.get("api_key").and_then(Value::as_str) {
                    let trimmed = v.trim();
                    self.secrets.summary_api_key = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    };
                }
                if probe_ollama {
                    self.ollama_status = discover_ollama_models(&self.data.summary.ollama_endpoint);
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "refresh_ollama_models" => {
                self.ollama_status = discover_ollama_models(&self.data.summary.ollama_endpoint);
                let msg = self.ollama_status.message.clone();
                self.ok_resp(id, Some(msg), None)
            }

            "connect_provider" => {
                let provider = p
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if provider.is_empty() {
                    return self.err_resp(id, "Provider is required");
                }
                let account_label = p
                    .get("account_label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let api_key = p
                    .get("api_key")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let endpoint = p
                    .get("endpoint")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let default_model = p.get("model").and_then(Value::as_str).unwrap_or("").trim();

                let needs_key = !matches!(
                    provider,
                    "Built-in AI" | "Built-in AI (Local LLM)" | "Ollama"
                );
                if needs_key && api_key.is_empty() {
                    return self
                        .err_resp(id, format!("An API key is required to connect {provider}"));
                }

                let pid = format!(
                    "prov-{}",
                    provider
                        .to_lowercase()
                        .chars()
                        .filter(|c| c.is_alphanumeric())
                        .collect::<String>()
                );
                if !api_key.is_empty() {
                    self.secrets
                        .provider_api_keys
                        .insert(provider.to_string(), api_key.to_string());
                    self.secrets.summary_api_key = Some(api_key.to_string());
                }
                if !endpoint.is_empty() {
                    if provider == "Ollama" {
                        self.data.summary.ollama_endpoint = endpoint.to_string();
                    } else {
                        self.data.summary.custom_endpoint = endpoint.to_string();
                    }
                }

                let fallback_model = match provider {
                    "OpenAI" => "gpt-4o-mini",
                    "Claude" | "Anthropic" => "claude-sonnet-4-20250514",
                    "Groq" => "llama-3.3-70b-versatile",
                    "OpenRouter" => "anthropic/claude-sonnet-4",
                    "Ollama" => "qwen2.5:7b",
                    "Custom" => "custom-model",
                    _ => "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
                };
                let model_val = if default_model.is_empty() {
                    fallback_model.to_string()
                } else {
                    default_model.to_string()
                };
                let label_val = if account_label.is_empty() {
                    format!("{provider} Account")
                } else {
                    account_label.to_string()
                };

                let entry = ConnectedProvider {
                    id: pid.clone(),
                    provider: provider.to_string(),
                    display_name: provider.to_string(),
                    account_label: label_val,
                    default_model: model_val,
                    endpoint: endpoint.to_string(),
                    has_api_key: !api_key.is_empty(),
                    usage_percent: 0,
                    usage_label: "0%".into(),
                    connected: true,
                };
                if let Some(existing) = self
                    .data
                    .summary
                    .connected_providers
                    .iter_mut()
                    .find(|x| x.id == pid || x.provider.eq_ignore_ascii_case(provider))
                {
                    *existing = entry;
                } else {
                    self.data.summary.connected_providers.push(entry);
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(
                    id,
                    Some(format!("Connected {provider} (key stored in 0600 secrets)")),
                    Some(serde_json::json!({ "provider_id": pid })),
                )
            }

            "remove_provider" => {
                let Some(pid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing provider id");
                };
                if let Some(pos) = self
                    .data
                    .summary
                    .connected_providers
                    .iter()
                    .position(|x| x.id == pid)
                {
                    let removed = self.data.summary.connected_providers.remove(pos);
                    if let Some(old_key) = self.secrets.provider_api_keys.remove(&removed.provider)
                    {
                        if self.secrets.summary_api_key.as_deref() == Some(old_key.as_str()) {
                            self.secrets.summary_api_key = None;
                        }
                    }
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(
                        id,
                        Some(format!("Removed provider {}", removed.display_name)),
                        None,
                    );
                }
                self.err_resp(id, "Provider not found")
            }

            "set_default_models" => {
                if let Some(prov) = p.get("provider").and_then(Value::as_str) {
                    self.data.summary.provider = prov.to_string();
                }
                if let Some(m) = p.get("default_model").and_then(Value::as_str) {
                    self.data.summary.model = m.to_string();
                }
                if let Some(lm) = p.get("light_model").and_then(Value::as_str) {
                    self.data.summary.light_model = lm.to_string();
                }
                if let Some(tm) = p.get("transcription_model").and_then(Value::as_str) {
                    self.data.transcription.model = tm.to_string();
                    self.data.transcription.model_tier = match tm {
                        "ggml-tiny.en.bin" => "Lightning".into(),
                        "ggml-base.en.bin" => "Compact".into(),
                        "ggml-large-v3-turbo.bin" => "Precise".into(),
                        _ => self.data.transcription.model_tier.clone(),
                    };
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some("Updated default models".into()), None)
            }

            "download_gguf_model" => {
                let model_name = p
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.data.summary.model)
                    .to_string();
                let models_dir = PathBuf::from(&self.data.summary.llama_models_dir);
                match download_gguf_model(&models_dir, &model_name) {
                    Ok((path, size)) => {
                        self.data.summary.model = model_name.clone();
                        self.active_job = Some(ActiveJobState {
                            id: format!("job-gguf-{}", Local::now().format("%H%M%S")),
                            kind: "download".into(),
                            label: format!("Downloaded {model_name}"),
                            stage: format!(
                                "Verified GGUF header ({:.1} MB) at {}",
                                size as f64 / (1024.0 * 1024.0),
                                path.display()
                            ),
                            progress: 100,
                            cancelled: false,
                            completed: true,
                            error: None,
                        });
                        let _ = self.persist();
                        self.ok_resp(
                            id,
                            Some(format!(
                                "Downloaded and verified GGUF model {model_name} ({:.1} MB)",
                                size as f64 / (1024.0 * 1024.0)
                            )),
                            None,
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "create_template" => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("").trim();
                if name.is_empty() {
                    return self.err_resp(id, "Template name is required");
                }
                let desc = p
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("Custom summary template")
                    .trim();
                let sections_csv = p
                    .get("sections")
                    .and_then(Value::as_str)
                    .unwrap_or("Summary, Action Items");
                let sections: Vec<TemplateSection> = sections_csv
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| TemplateSection {
                        title: s.to_string(),
                        instruction: format!("Summarize {s}"),
                        format: if s.to_lowercase().contains("action") {
                            "table".into()
                        } else {
                            "paragraph".into()
                        },
                        item_format: if s.to_lowercase().contains("action") {
                            Some(
                                "| **Owner** | **Action** | **Timestamp** |\n| --- | --- | --- |"
                                    .into(),
                            )
                        } else {
                            None
                        },
                    })
                    .collect();
                let tid = format!("custom_{}", Local::now().format("%Y%m%d%H%M%S%3f"));
                self.data.templates.push(SummaryTemplate {
                    id: tid.clone(),
                    name: name.to_string(),
                    description: desc.to_string(),
                    built_in: false,
                    sections,
                });
                self.data.selected_template_id = tid;
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some(format!("Created template '{name}'")), None)
            }

            "duplicate_template" => {
                let Some(tid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing template id");
                };
                let Some(orig) = self.data.templates.iter().find(|t| t.id == tid).cloned() else {
                    return self.err_resp(id, "Template not found");
                };
                let new_id = format!("{}_copy_{}", orig.id, Local::now().format("%H%M%S"));
                let mut copy = orig;
                copy.id = new_id.clone();
                copy.name = format!("{} (Copy)", copy.name);
                copy.built_in = false;
                self.data.templates.push(copy);
                self.data.selected_template_id = new_id;
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some("Duplicated template".into()), None)
            }

            "delete_template" => {
                let Some(tid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing template id");
                };
                if let Some(t) = self.data.templates.iter().find(|t| t.id == tid) {
                    if t.built_in {
                        return self.err_resp(id, "Built-in templates cannot be deleted");
                    }
                }
                self.data.templates.retain(|t| t.id != tid);
                if self.data.selected_template_id == tid {
                    self.data.selected_template_id = "standard_meeting".into();
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some("Deleted template".into()), None)
            }

            "export_template" => {
                let Some(tid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing template id");
                };
                let Some(tpl) = self.data.templates.iter().find(|t| t.id == tid).cloned() else {
                    return self.err_resp(id, "Template not found");
                };
                let out_dir =
                    PathBuf::from(&self.data.general.recordings_location).join("templates");
                let out_path = out_dir.join(format!("{}.json", tpl.id));
                match serde_json::to_vec_pretty(&tpl)
                    .map_err(|e| e.to_string())
                    .and_then(|b| atomic_write_bytes(&out_path, &b))
                {
                    Ok(()) => self.ok_resp(
                        id,
                        Some(format!("Exported template to {}", out_path.display())),
                        Some(serde_json::json!({ "path": out_path.to_string_lossy() })),
                    ),
                    Err(e) => self.err_resp(id, e),
                }
            }

            "import_template" => {
                let chosen: Option<PathBuf> =
                    if let Some(explicit) = p.get("path").and_then(Value::as_str) {
                        Some(PathBuf::from(explicit))
                    } else {
                        rfd::FileDialog::new()
                            .add_filter("Template JSON", &["json"])
                            .pick_file()
                    };
                let Some(path) = chosen else {
                    return self.ok_resp(id, None, None);
                };
                let raw = match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => return self.err_resp(id, format!("Read template failed: {e}")),
                };
                let mut tpl: SummaryTemplate = match serde_json::from_slice(&raw) {
                    Ok(t) => t,
                    Err(e) => return self.err_resp(id, format!("Invalid template JSON: {e}")),
                };
                tpl.built_in = false;
                if tpl.id.is_empty() || self.data.templates.iter().any(|t| t.id == tpl.id) {
                    tpl.id = format!("imported_{}", Local::now().format("%Y%m%d%H%M%S"));
                }
                let name = tpl.name.clone();
                self.data.selected_template_id = tpl.id.clone();
                self.data.templates.push(tpl);
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some(format!("Imported template '{name}'")), None)
            }

            "update_pro_config" => {
                if let Some(v) = p.get("diarization_enabled").and_then(Value::as_bool) {
                    self.data.pro.diarization_enabled = v;
                }
                if let Some(v) = p.get("diarization_mode").and_then(Value::as_str) {
                    self.data.pro.diarization_mode = v.to_string();
                }
                if let Some(v) = p.get("local_speaker_label").and_then(Value::as_str) {
                    self.data.pro.local_speaker_label = v.to_string();
                }
                if let Some(v) = p.get("diarization_python_path").and_then(Value::as_str) {
                    self.data.pro.diarization_python_path = v.trim().to_string();
                }
                if let Some(v) = p.get("diarization_model_path").and_then(Value::as_str) {
                    self.data.pro.diarization_model_path = v.trim().to_string();
                }
                if let Some(v) = p.get("diarization_threshold").and_then(Value::as_f64) {
                    self.data.pro.diarization_threshold = (v as f32).clamp(0.10, 0.99);
                }
                if let Some(v) = p.get("live_precompute").and_then(Value::as_bool) {
                    self.data.pro.live_precompute = v;
                }
                if let Some(v) = p.get("auto_match_profiles").and_then(Value::as_bool) {
                    self.data.pro.auto_match_profiles = v;
                }
                if let Some(v) = p
                    .get("preserve_hand_labels_on_retranscribe")
                    .and_then(Value::as_bool)
                {
                    self.data.pro.preserve_hand_labels_on_retranscribe = v;
                }
                if let Some(v) = p.get("meeting_detection_enabled").and_then(Value::as_bool) {
                    self.data.pro.meeting_detection_enabled = v;
                }
                if let Some(v) = p.get("license_key").and_then(Value::as_str) {
                    let t = v.trim();
                    self.secrets.license_key = if t.is_empty() {
                        None
                    } else {
                        Some(t.to_string())
                    };
                    self.data.pro.license_activated_on = if t.is_empty() {
                        "Not activated".into()
                    } else {
                        Local::now().format("%Y-%m-%d").to_string()
                    };
                }
                self.diarization_readiness = check_diarization_readiness(
                    &self.data.pro.diarization_python_path,
                    &self.data.pro.diarization_model_path,
                    self.data.pro.diarization_threshold,
                );
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "check_diarization_readiness" => {
                self.diarization_readiness = check_diarization_readiness(
                    &self.data.pro.diarization_python_path,
                    &self.data.pro.diarization_model_path,
                    self.data.pro.diarization_threshold,
                );
                let msg = self.diarization_readiness.message.clone();
                self.ok_resp(id, Some(msg), None)
            }

            "download_diarization_model" => {
                let model_path = PathBuf::from(&self.data.pro.diarization_model_path);
                match download_diarization_model(&model_path) {
                    Ok((path, size)) => {
                        self.diarization_readiness = check_diarization_readiness(
                            &self.data.pro.diarization_python_path,
                            &self.data.pro.diarization_model_path,
                            self.data.pro.diarization_threshold,
                        );
                        self.active_job = Some(ActiveJobState {
                            id: format!("job-diar-{}", Local::now().format("%H%M%S")),
                            kind: "download".into(),
                            label: "Downloaded WeSpeaker ResNet34 ONNX".into(),
                            stage: format!(
                                "Verified ONNX size ({:.1} MB) at {}",
                                size as f64 / (1024.0 * 1024.0),
                                path.display()
                            ),
                            progress: 100,
                            cancelled: false,
                            completed: true,
                            error: None,
                        });
                        let _ = self.persist();
                        self.ok_resp(
                            id,
                            Some(format!(
                                "Downloaded and verified WeSpeaker ResNet34 ONNX ({:.1} MB)",
                                size as f64 / (1024.0 * 1024.0)
                            )),
                            None,
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "reveal_license_key" => {
                // Dedicated explicit user-action IPC: returns the real stored key ONLY in `result`,
                // never in `snapshot` or `message`.
                let key = self.secrets.license_key.clone();
                self.ok_resp(id, None, Some(serde_json::json!({ "license_key": key })))
            }

            "copy_license_key" => {
                // Dedicated explicit user-action IPC: copies the real stored key directly to
                // clipboard without exposing it in snapshot or toast.
                let Some(ref key) = self.secrets.license_key else {
                    return self.err_resp(id, "No local license key is stored");
                };
                if key.trim().is_empty() {
                    return self.err_resp(id, "No local license key is stored");
                }
                match copy_to_system_clipboard(key) {
                    Ok(()) => self.ok_resp(
                        id,
                        Some("Copied stored local license key to clipboard".into()),
                        None,
                    ),
                    Err(e) => self.err_resp(id, e),
                }
            }

            "add_speaker_profile" => {
                let name = p
                    .get("display_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if name.is_empty() {
                    return self.err_resp(id, "Speaker name is required");
                }
                let role = p
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("Participant")
                    .trim();
                let idx = self.data.speaker_profiles.len();
                self.data.speaker_profiles.push(SpeakerProfile {
                    id: format!("prof-{}", Local::now().format("%H%M%S%3f")),
                    speaker_key: format!("SPEAKER_{idx:02}"),
                    display_name: name.to_string(),
                    role: if role.is_empty() {
                        "Participant".into()
                    } else {
                        role.to_string()
                    },
                    color_idx: idx % 6,
                    sample_count: 1,
                    last_seen: Local::now().format("%Y-%m-%d %H:%M").to_string(),
                    embedding: Vec::new(),
                });
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some(format!("Added speaker profile '{name}'")), None)
            }

            "delete_speaker_profile" => {
                let Some(pid) = p.get("id").and_then(Value::as_str) else {
                    return self.err_resp(id, "Missing profile id");
                };
                self.data.speaker_profiles.retain(|pr| pr.id != pid);
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, Some("Removed speaker profile".into()), None)
            }

            "update_gateway" => {
                if let Some(v) = p.get("enabled").and_then(Value::as_bool) {
                    self.data.gateway.enabled = v;
                }
                if let Some(v) = p.get("port").and_then(Value::as_u64) {
                    self.data.gateway.port = (v as u16).clamp(1024, 65535);
                }
                if let Some(v) = p.get("lan_bind").and_then(Value::as_bool) {
                    self.data.gateway.lan_bind = v;
                }
                if let Some(v) = p.get("webhooks_enabled").and_then(Value::as_bool) {
                    self.data.gateway.webhooks_enabled = v;
                }
                if let Some(v) = p.get("webhook_allowlist").and_then(Value::as_str) {
                    self.data.gateway.webhook_allowlist = v.to_string();
                }
                if let Some(v) = p.get("pairing_window_active").and_then(Value::as_bool) {
                    self.data.gateway.pairing_window_active = v;
                }
                if let Some(name) = p.get("mint_key_name").and_then(Value::as_str) {
                    let n = name.trim();
                    if !n.is_empty() {
                        let key_id = format!("key-{}", Local::now().format("%H%M%S%3f"));
                        let raw_token = format!(
                            "mnp_live_{}_{:04x}",
                            Local::now().format("%Y%m%d%H%M%S"),
                            self.data.gateway.keys.len() + 137
                        );
                        let preview = redact_api_key(&raw_token);
                        self.secrets
                            .gateway_tokens
                            .insert(key_id.clone(), raw_token);
                        self.data.gateway.keys.push(GatewayKey {
                            id: key_id,
                            name: n.to_string(),
                            token_preview: preview,
                            scopes: vec!["meetings:read".into(), "transcripts:read".into()],
                            enabled: true,
                            created_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
                        });
                        self.data.gateway.audit_log.insert(
                            0,
                            AuditEntry {
                                timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                                consumer: n.to_string(),
                                method: "POST".into(),
                                path: "/admin/keys".into(),
                                status: 201,
                            },
                        );
                    }
                }
                if let Some(kid) = p.get("revoke_key_id").and_then(Value::as_str) {
                    self.data.gateway.keys.retain(|k| k.id != kid);
                    self.secrets.gateway_tokens.remove(kid);
                    self.data.gateway.audit_log.insert(
                        0,
                        AuditEntry {
                            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            consumer: "admin".into(),
                            method: "DELETE".into(),
                            path: format!("/admin/keys/{kid}"),
                            status: 200,
                        },
                    );
                }
                if let Some(kid) = p.get("toggle_key_id").and_then(Value::as_str) {
                    if let Some(k) = self.data.gateway.keys.iter_mut().find(|k| k.id == kid) {
                        k.enabled = !k.enabled;
                    }
                }
                self.sync_gateway_server();
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            "update_notifications" => {
                if let Some(v) = p.get("show_recording_started").and_then(Value::as_bool) {
                    self.data.notifications.show_recording_started = v;
                }
                if let Some(v) = p.get("show_recording_stopped").and_then(Value::as_bool) {
                    self.data.notifications.show_recording_stopped = v;
                }
                if let Some(v) = p
                    .get("show_transcription_complete")
                    .and_then(Value::as_bool)
                {
                    self.data.notifications.show_transcription_complete = v;
                }
                if let Some(v) = p.get("show_meeting_reminders").and_then(Value::as_bool) {
                    self.data.notifications.show_meeting_reminders = v;
                }
                if let Some(v) = p.get("respect_do_not_disturb").and_then(Value::as_bool) {
                    self.data.notifications.respect_do_not_disturb = v;
                }
                if let Some(v) = p.get("notification_sound").and_then(Value::as_bool) {
                    self.data.notifications.notification_sound = v;
                }
                if let Some(v) = p
                    .get("meeting_reminder_primary_min")
                    .and_then(Value::as_u64)
                {
                    self.data.notifications.meeting_reminder_primary_min = (v as u32).clamp(1, 60);
                }
                if let Some(v) = p
                    .get("meeting_reminder_secondary_min")
                    .and_then(Value::as_u64)
                {
                    self.data.notifications.meeting_reminder_secondary_min =
                        (v as u32).clamp(1, 60);
                }
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
            }

            other => self.err_resp(id, format!("Unknown IPC command: {other}")),
        }
    }
}

pub fn ensure_parent_dir(path: &Path) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
}

#[cfg(test)]
mod recording_tests {
    use super::*;

    #[test]
    fn no_summary_from_blank_audio() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctrl = AppController::new(tmp.path().to_owned());
        let meeting = &mut ctrl.data.meetings[0];
        meeting.segments.clear();
        let mid = meeting.id.clone();
        let response = ctrl.handle_request(IpcRequest {
            id: 1,
            cmd: "generate_summary".into(),
            payload: serde_json::json!({"meeting_id":mid, "use_deterministic_fallback":true}),
        });
        assert!(response.error.unwrap().contains("No transcript"));
    }

    #[test]
    fn unattended_lifecycle_with_silent_input() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctrl = AppController::new(tmp.path().to_owned());
        ctrl.data.general.notifications_enabled = false;
        ctrl.data.general.recordings_location = tmp.path().display().to_string();
        ctrl.data.pro.meeting_detection_enabled = true;
        ctrl.data.recordings.default_mic_device = "fixture:silent-wav".into();
        ctrl.data.recordings.ignored_apps.clear();
        ctrl.data.recordings.auto_record_start_enabled = true;
        ctrl.data.recordings.auto_record_end_enabled = true;
        ctrl.data.summary.auto_summary = false;
        let active = || Ok(vec!["us.zoom.xos".into()]);
        let idle = || Ok(vec![]);
        let elapsed = || Some(Instant::now() - std::time::Duration::from_secs(61));
        let request = |cmd: &str, paused| IpcRequest {
            id: 1,
            cmd: cmd.into(),
            payload: serde_json::json!({"paused": paused}),
        };
        ctrl.process_detection(idle(), 1, 3, 60);
        ctrl.process_detection(active(), 1, 3, 60);
        ctrl.detected_since = elapsed();
        ctrl.process_detection(Err("offline".into()), 1, 3, 60);
        ctrl.process_detection(active(), 1, 3, 60);
        assert_eq!(ctrl.detection_state.pending_start_seconds, Some(3));
        assert!(ctrl.live_recorder.is_none());
        ctrl.detected_since = elapsed();
        ctrl.process_detection(active(), 1, 3, 60);
        assert_eq!(ctrl.detection_state.auto_started_count, 1);
        for paused in [true, false] {
            assert!(ctrl.handle_request(request("pause_recording", paused)).ok);
            assert_eq!(
                ctrl.live_recorder
                    .as_ref()
                    .unwrap()
                    .paused
                    .load(Ordering::SeqCst),
                paused
            );
        }
        ctrl.process_detection(idle(), 1, 3, 60);
        assert_eq!(ctrl.detection_state.pending_end_seconds, Some(60));
        ctrl.process_detection(active(), 1, 3, 60);
        assert!(ctrl.absent_since.is_none());
        ctrl.process_detection(idle(), 1, 3, 60);
        assert!(ctrl.handle_request(request("stop_recording", false)).ok);
        ctrl.process_detection(active(), 1, 3, 60);
        assert!(ctrl.detected_since.is_none());
        ctrl.process_detection(idle(), 1, 3, 60);
        ctrl.process_detection(active(), 1, 3, 60);
        ctrl.alert_bundle = "us.zoom.xos".into();
        ctrl.resolve_alert(Some(10), || panic!("dismissal should not poll"));
        ctrl.process_detection(active(), 1, 3, 60);
        assert!(ctrl.auto_start_blocked);
        ctrl.process_detection(idle(), 1, 3, 60);
        ctrl.process_detection(active(), 1, 3, 60);
        ctrl.resolve_alert(Some(11), idle);
        assert!(ctrl.live_recorder.is_none());
        assert!(ctrl.detection_state.pending_start_seconds.is_none());
        ctrl.process_detection(active(), 1, 3, 60);
        ctrl.resolve_alert(Some(11), active);
        assert_eq!(ctrl.detection_state.auto_started_count, 2);
        ctrl.process_detection(idle(), 1, 3, 60);
        ctrl.absent_since = elapsed();
        ctrl.process_detection(idle(), 1, 3, 60);
        assert!(ctrl.live_recorder.is_none());
        assert!(!ctrl.auto_start_blocked);
        assert_eq!(ctrl.data.meetings[0].status, MeetingStatus::Completed);
        ctrl.data.recordings.auto_record_start_enabled = false;
        ctrl.resolve_alert(Some(11), || panic!("auto-start disabled"));
        assert!(ctrl.live_recorder.is_none());
        ctrl.process_detection(idle(), 1, 3, 60);
        ctrl.resolve_alert(Some(0), active);
        assert!(ctrl.live_recorder.is_some());
        assert!(ctrl.handle_request(request("stop_recording", false)).ok);
    }

    #[test]
    fn manual_stop_blocks_repeated_detection_until_apps_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctrl = AppController::new(tmp.path().to_owned());
        ctrl.data.recordings.auto_record_start_enabled = true;
        ctrl.data.recordings.ignored_apps.clear();
        let teams = || Ok(vec!["com.microsoft.teams2".to_string()]);
        ctrl.process_detection(teams(), 1, 25, 60);
        assert!(ctrl.detection_state.pending_start_seconds.is_some());
        ctrl.suppress_auto_start();
        for poll in [teams(), Err("poll failed".into()), teams()] {
            ctrl.process_detection(poll, 1, 25, 60);
            assert!(ctrl.detection_state.pending_start_seconds.is_none());
            assert!(ctrl.detected_since.is_none());
        }
        ctrl.process_detection(Ok(vec![]), 1, 25, 60);
        ctrl.process_detection(teams(), 1, 25, 60);
        assert_eq!(ctrl.detection_state.pending_start_seconds, Some(25));
    }
}

// Retention is opt-in and limited to WAVs created by the recorder, never external imports.
fn expire_local_recordings(data: &mut AppData) -> bool {
    let Some(days @ (7 | 30 | 90)) = data.general.auto_delete_days else {
        return false;
    };
    let cutoff = Local::now().naive_local() - chrono::Duration::days(i64::from(days));
    let mut changed = false;
    for m in &mut data.meetings {
        if !m.id.starts_with("mtg-rec-") || m.status != MeetingStatus::Completed {
            continue;
        }
        let Ok(date) = chrono::NaiveDateTime::parse_from_str(&m.created_at, "%Y-%m-%d %H:%M")
        else {
            continue;
        };
        if date >= cutoff {
            continue;
        }
        let Some(path) = m.audio_path.as_deref().map(Path::new) else {
            continue;
        };
        if path.parent() != Some(Path::new(&data.general.recordings_location))
            || path.file_stem().and_then(|x| x.to_str()) != Some(m.id.as_str())
            || path.extension().and_then(|x| x.to_str()) != Some("wav")
        {
            continue;
        }
        if fs::remove_file(path).is_ok() {
            m.audio_path = None;
            m.audio_url = None;
            m.audio_size_bytes = None;
            changed = true;
        }
    }
    changed
}
#[test]
fn retention_preserves_notes_and_external_files() {
    let tmp = tempfile::tempdir().unwrap();
    let mut d = AppData::default_with_recordings_dir(tmp.path().to_string_lossy().into_owned());
    let path = tmp.path().join("mtg-rec-123.wav");
    fs::write(&path, "sample").unwrap();
    let m = &mut d.meetings[0];
    m.id = "mtg-rec-123".into();
    m.status = MeetingStatus::Completed;
    m.created_at = "2000-01-01 12:00".into();
    m.audio_path = Some(path.to_string_lossy().into_owned());
    assert!(!expire_local_recordings(&mut d));
    d.general.auto_delete_days = Some(30);
    d.general.recordings_location = tmp.path().join("other").to_string_lossy().into_owned();
    assert!(!expire_local_recordings(&mut d));
    d.general.recordings_location = tmp.path().to_string_lossy().into_owned();
    assert!(expire_local_recordings(&mut d));
    assert!(!path.exists() && !d.meetings[0].segments.is_empty());
}

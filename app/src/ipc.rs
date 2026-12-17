use crate::engine::*;
use crate::models::*;
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    pub capture: CaptureCapability,
    pub active_job: Option<ActiveJobState>,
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

pub struct AppController {
    pub data_dir: PathBuf,
    pub data: AppData,
    pub secrets: SecretsStore,
    pub active_job: Option<ActiveJobState>,
}

impl AppController {
    pub fn new(data_dir: PathBuf) -> Self {
        let (data, secrets) = load_state_from_dir(&data_dir);
        Self {
            data_dir,
            data,
            secrets,
            active_job: None,
        }
    }

    pub fn snapshot(&self) -> AppSnapshot {
        AppSnapshot {
            shows_pro_sidebar_nav: self.data.ui_mode.shows_pro_sidebar_nav(),
            data: self.data.clone(),
            storage: compute_storage_info(&self.data.general.recordings_location),
            usage: self.data.compute_usage_stats(),
            models: check_model_readiness(&self.data_dir),
            capture: probe_capture_capability(),
            active_job: self.active_job.clone(),
        }
    }

    fn persist(&mut self) -> Result<(), String> {
        self.data.recordings.clamp_auto_record_delays();
        sync_secret_flags(&mut self.data, &self.secrets);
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

    pub fn handle_request(&mut self, req: IpcRequest) -> IpcResponse {
        let id = req.id;
        let p = req.payload;
        match req.cmd.as_str() {
            "bootstrap" => self.ok_resp(id, None, None),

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
                self.ok_resp(
                    id,
                    Some(format!("Switched to {:?} mode", self.data.ui_mode)),
                    None,
                )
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
                    Some("Created new meeting note (no live audio capture linked)".into()),
                    Some(serde_json::json!({ "meeting_id": mid })),
                )
            }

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
                let profiles = self.data.speaker_profiles.clone();
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    if let Some(seg) = m.segments.iter_mut().find(|s| s.id == seg_id) {
                        if let Some(name) = speaker_name {
                            if let Some(pr) = profiles.iter().find(|pr| pr.display_name == name) {
                                seg.speaker_key = pr.speaker_key.clone();
                            }
                            seg.speaker_name = name;
                            seg.hand_edited_speaker = true;
                        } else if !profiles.is_empty() {
                            let cur = profiles
                                .iter()
                                .position(|pr| pr.display_name == seg.speaker_name)
                                .unwrap_or(0);
                            let next = &profiles[(cur + 1) % profiles.len()];
                            seg.speaker_key = next.speaker_key.clone();
                            seg.speaker_name = next.display_name.clone();
                            seg.hand_edited_speaker = true;
                        }
                        let assigned = seg.speaker_name.clone();
                        if let Err(e) = self.persist() {
                            return self.err_resp(id, e);
                        }
                        return self.ok_resp(
                            id,
                            Some(format!(
                                "Speaker set to {assigned} (preserved on re-transcribe)"
                            )),
                            None,
                        );
                    }
                }
                self.err_resp(id, "Segment not found")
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
                if let Some(m) = self.data.meetings.iter_mut().find(|m| m.id == mid) {
                    let rec = generate_template_summary(m, &tpl, &sum_cfg);
                    let label = if rec.is_deterministic_local {
                        format!("Generated deterministic local summary using '{}'", tpl.name)
                    } else {
                        format!("Generated summary using '{}'", tpl.name)
                    };
                    m.summary = Some(rec);
                    if let Err(e) = self.persist() {
                        return self.err_resp(id, e);
                    }
                    return self.ok_resp(id, Some(label), None);
                }
                self.err_resp(id, "Meeting not found")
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
                    Ok(path) => self.ok_resp(
                        id,
                        Some(format!("Exported to {}", path.display())),
                        Some(serde_json::json!({ "path": path.to_string_lossy() })),
                    ),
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
                    } else {
                        rfd::FileDialog::new()
                            .add_filter(
                                "Audio & Video",
                                &["wav", "mp3", "m4a", "flac", "ogg", "mp4", "mov", "webm"],
                            )
                            .pick_file()
                    };
                let Some(file_path) = chosen else {
                    return self.ok_resp(id, Some("Import cancelled".into()), None);
                };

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

                match inspect_and_create_imported_meeting(
                    &file_path,
                    &self.data.transcription.provider,
                    &self.data.transcription.model,
                    self.data.pro.diarization_enabled,
                ) {
                    Ok(meeting) => {
                        let mid = meeting.id.clone();
                        let size = meeting.audio_size_bytes.unwrap_or(0);
                        self.data.meetings.insert(0, meeting);
                        self.data.selected_meeting_id = Some(mid.clone());
                        self.active_job = Some(ActiveJobState {
                            id: job_id,
                            kind: "import".into(),
                            label: format!("Imported {fname}"),
                            stage: format!(
                                "Metadata verified ({size} bytes). Local ASR weights not attached — transcript ready for manual notes or external ASR."
                            ),
                            progress: 100,
                            cancelled: false,
                            completed: true,
                            error: None,
                        });
                        if let Err(e) = self.persist() {
                            return self.err_resp(id, e);
                        }
                        self.ok_resp(
                            id,
                            Some(format!("Imported {fname} ({size} bytes)")),
                            Some(serde_json::json!({ "meeting_id": mid })),
                        )
                    }
                    Err(e) => self.err_resp(id, e),
                }
            }

            "cancel_job" => {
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
                    apply_retranscription(m, &prov, &model, preserve, &tcfg);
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
                    self.data.general.auto_delete_days = days.as_u64().map(|d| d as u32);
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
                }
                if let Some(v) = p
                    .get("auto_record_start_delay_seconds")
                    .and_then(Value::as_u64)
                {
                    self.data.recordings.auto_record_start_delay_seconds = v as u32;
                }
                if let Some(v) = p.get("auto_record_end_enabled").and_then(Value::as_bool) {
                    self.data.recordings.auto_record_end_enabled = v;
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
                    self.data.recordings.default_mic_device = v.to_string();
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
                if let Some(v) = p.get("auto_summary").and_then(Value::as_bool) {
                    self.data.summary.auto_summary = v;
                }
                if let Some(v) = p.get("summary_language").and_then(Value::as_str) {
                    self.data.summary.summary_language = v.to_string();
                }
                if let Some(v) = p.get("provider").and_then(Value::as_str) {
                    self.data.summary.provider = v.to_string();
                }
                if let Some(v) = p.get("model").and_then(Value::as_str) {
                    self.data.summary.model = v.to_string();
                }
                if let Some(v) = p.get("ollama_endpoint").and_then(Value::as_str) {
                    self.data.summary.ollama_endpoint = v.to_string();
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
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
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
                if let Err(e) = self.persist() {
                    return self.err_resp(id, e);
                }
                self.ok_resp(id, None, None)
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
                        let idx = self.data.gateway.keys.len() + 1;
                        self.data.gateway.keys.push(GatewayKey {
                            id: format!("key-{}", Local::now().format("%H%M%S%3f")),
                            name: n.to_string(),
                            token_preview: format!(
                                "mnp_live_{:04x}••••e2{:02x}",
                                idx * 137,
                                idx * 19
                            ),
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

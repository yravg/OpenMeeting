use serde::{Deserialize, Serialize};

pub const AUTO_RECORD_START_MIN_SECS: u32 = 3;
pub const AUTO_RECORD_START_MAX_SECS: u32 = 300;
pub const AUTO_RECORD_START_DEFAULT_SECS: u32 = 15;

pub const AUTO_RECORD_END_MIN_SECS: u32 = 10;
pub const AUTO_RECORD_END_MAX_SECS: u32 = 300;
pub const AUTO_RECORD_END_DEFAULT_SECS: u32 = 60;

pub const CUSTOM_WORDS_THRESHOLD_DEFAULT: f32 = 0.20;
pub const VAD_SAMPLE_RATE_DEFAULT: u32 = 16000;
pub const VAD_PRE_ROLL_MS_DEFAULT: u32 = 300;
pub const VAD_REDEMPTION_MS_DEFAULT: u32 = 400;
pub const LOUDNESS_TARGET_LUFS_DEFAULT: f32 = -23.0;
pub const LOUDNESS_BATCH_SAMPLES_DEFAULT: u32 = 512;
pub const SUMMARY_CANCEL_DRAIN_SECS: u32 = 35;

/// Exact 9 bundle IDs from `meeting_detection::default_ignored_apps` (`0x100c402b4`).
pub const DEFAULT_IGNORED_APPS: [&str; 9] = [
    "com.obsproject.obs-studio",
    "so.cap.desktop",
    "com.apple.QuickTimePlayerX",
    "com.telestream.screenflow9",
    "com.techsmith.camtasia2021",
    "com.reincubate.camostudio",
    "com.ecamm.EcammLive",
    "com.loom.desktop",
    "us.zoom.ringcentral",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UiMode {
    #[default]
    Simple,
    Full,
}

impl UiMode {
    pub fn shows_pro_sidebar_nav(self) -> bool {
        matches!(self, UiMode::Full)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeetingStatus {
    Completed,
    Recording,
    Paused,
    Interrupted,
    Importing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub id: u64,
    pub timestamp: String,
    pub audio_start_time: f64,
    pub audio_end_time: f64,
    pub speaker_key: String,
    pub speaker_name: String,
    pub text: String,
    pub confidence: f32,
    pub hand_edited_speaker: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryRecord {
    pub template_id: String,
    pub template_name: String,
    pub provider: String,
    pub model: String,
    pub language: String,
    pub is_deterministic_local: bool,
    #[serde(default)]
    pub generation_source: String,
    #[serde(default)]
    pub generation_duration_ms: Option<u64>,
    pub generated_at: String,
    pub markdown: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub duration_seconds: Option<f64>,
    pub status: MeetingStatus,
    pub engine_used: String,
    pub model_used: String,
    pub audio_path: Option<String>,
    pub audio_size_bytes: Option<u64>,
    #[serde(default)]
    pub audio_sample_rate: Option<u32>,
    #[serde(default)]
    pub audio_channels: Option<u16>,
    #[serde(default)]
    pub audio_bit_depth: Option<u16>,
    #[serde(default)]
    pub audio_codec: Option<String>,
    #[serde(default)]
    pub audio_modified_at: Option<String>,
    #[serde(default)]
    pub audio_url: Option<String>,
    #[serde(default)]
    pub transcription_note: Option<String>,
    pub diarized: bool,
    pub segments: Vec<TranscriptSegment>,
    pub summary: Option<SummaryRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerProfile {
    pub id: String,
    pub speaker_key: String,
    pub display_name: String,
    pub role: String,
    pub color_idx: usize,
    pub sample_count: u32,
    pub last_seen: String,
    #[serde(default)]
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateSection {
    pub title: String,
    pub instruction: String,
    pub format: String,
    pub item_format: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub built_in: bool,
    pub sections: Vec<TemplateSection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomWord {
    pub term: String,
    pub replacement: String,
    pub case_sensitive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    pub notifications_enabled: bool,
    pub recordings_location: String,
    /// `None` = Never, or `Some(7 | 30 | 90)`.
    pub auto_delete_days: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordingsConfig {
    pub floating_pill_enabled: bool,
    pub floating_vertical: String,
    pub floating_horizontal: String,
    pub custom_shortcut: String,
    pub auto_record_start_enabled: bool,
    pub auto_record_start_delay_seconds: u32,
    pub auto_record_end_enabled: bool,
    pub auto_record_end_delay_seconds: u32,
    pub check_interval_seconds: u32,
    pub ignored_apps: Vec<String>,
    pub save_audio_recordings: bool,
    pub recording_start_notification: bool,
    pub default_mic_device: String,
    #[serde(default)]
    pub teams_on_manual_start: bool,
    pub default_system_device: String,
}

impl RecordingsConfig {
    /// Mirrors `MeetingDetectionConfig::clamp_auto_record_delays` (`0x100c2d498`):
    /// start delay clamped to `3..=300`, end delay clamped to `10..=300`.
    pub fn clamp_auto_record_delays(&mut self) {
        self.auto_record_start_delay_seconds = self
            .auto_record_start_delay_seconds
            .clamp(AUTO_RECORD_START_MIN_SECS, AUTO_RECORD_START_MAX_SECS);
        self.auto_record_end_delay_seconds = self
            .auto_record_end_delay_seconds
            .clamp(AUTO_RECORD_END_MIN_SECS, AUTO_RECORD_END_MAX_SECS);
        self.check_interval_seconds = self.check_interval_seconds.clamp(1, 300);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionConfig {
    pub provider: String,
    pub model: String,
    pub model_tier: String,
    #[serde(default = "crate::whisper::default_whisper_binary_path")]
    pub whisper_binary_path: String,
    #[serde(default = "crate::whisper::default_whisper_models_dir")]
    pub whisper_models_dir: String,
    pub custom_endpoint: String,
    pub language: String,
    pub has_api_key: bool,
    pub api_key_masked: String,
    pub vad_sample_rate: u32,
    pub vad_pre_roll_ms: u32,
    pub vad_redemption_ms: u32,
    pub vad_threshold: f32,
    pub loudness_target_lufs: f32,
    pub loudness_batch_samples: u32,
    pub aec_enabled: bool,
    pub noise_suppression: bool,
    pub loudness_normalizer: bool,
    pub true_peak_limiter: bool,
    pub custom_words_enabled: bool,
    pub custom_words_threshold: f32,
    pub custom_words: Vec<CustomWord>,
    pub initial_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectedProvider {
    pub id: String,
    pub provider: String,
    pub display_name: String,
    pub account_label: String,
    pub default_model: String,
    pub endpoint: String,
    pub has_api_key: bool,
    pub usage_percent: u8,
    pub usage_label: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryConfig {
    pub auto_summary: bool,
    pub summary_language: String,
    #[serde(default = "default_quick_languages")]
    pub quick_languages: Vec<String>,
    pub provider: String,
    pub model: String,
    #[serde(default = "default_light_model")]
    pub light_model: String,
    #[serde(default = "crate::llm::default_llama_binary_path")]
    pub llama_binary_path: String,
    #[serde(default = "crate::llm::default_llama_models_dir")]
    pub llama_models_dir: String,
    pub ollama_endpoint: String,
    pub custom_endpoint: String,
    pub has_api_key: bool,
    pub api_key_masked: String,
    pub custom_prompt: String,
    pub cancel_drain_timeout_secs: u32,
    #[serde(default = "default_connected_providers")]
    pub connected_providers: Vec<ConnectedProvider>,
}

pub fn default_quick_languages() -> Vec<String> {
    vec!["English".into(), "Indonesian".into(), "Mandarin".into()]
}

pub fn default_light_model() -> String {
    "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf".into()
}

pub fn default_connected_providers() -> Vec<ConnectedProvider> {
    vec![
        ConnectedProvider {
            id: "prov-builtin".into(),
            provider: "Built-in AI".into(),
            display_name: "Built-in AI".into(),
            account_label: "Local GGUF Runtime (Offline)".into(),
            default_model: crate::llm::default_gguf_model_name(),
            endpoint: String::new(),
            has_api_key: false,
            usage_percent: 0,
            usage_label: "0%".into(),
            connected: true,
        },
        ConnectedProvider {
            id: "prov-ollama".into(),
            provider: "Ollama".into(),
            display_name: "Ollama".into(),
            account_label: "http://localhost:11434".into(),
            default_model: "qwen2.5:7b".into(),
            endpoint: "http://localhost:11434".into(),
            has_api_key: false,
            usage_percent: 0,
            usage_label: "0%".into(),
            connected: true,
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProConfig {
    pub diarization_enabled: bool,
    pub diarization_mode: String,
    pub local_speaker_label: String,
    #[serde(default = "crate::diarize::default_diarization_python_path")]
    pub diarization_python_path: String,
    #[serde(default = "crate::diarize::default_diarization_model_path")]
    pub diarization_model_path: String,
    #[serde(default = "crate::diarize::default_diarization_threshold")]
    pub diarization_threshold: f32,
    pub live_precompute: bool,
    pub auto_match_profiles: bool,
    pub preserve_hand_labels_on_retranscribe: bool,
    pub meeting_detection_enabled: bool,
    #[serde(default)]
    pub has_license_key: bool,
    pub license_key_masked: String,
    pub license_status: String,
    pub license_generated_on: String,
    pub license_activated_on: String,
    pub license_expiry: String,
    pub license_unlocked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayKey {
    pub id: String,
    pub name: String,
    pub token_preview: String,
    pub scopes: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp: String,
    pub consumer: String,
    pub method: String,
    pub path: String,
    pub status: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayConfig {
    pub enabled: bool,
    pub port: u16,
    pub lan_bind: bool,
    pub webhooks_enabled: bool,
    pub webhook_allowlist: String,
    pub pairing_window_active: bool,
    pub pairing_code: String,
    pub keys: Vec<GatewayKey>,
    pub audit_log: Vec<AuditEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationConfig {
    pub show_recording_started: bool,
    pub show_recording_stopped: bool,
    pub show_recording_paused: bool,
    pub show_recording_resumed: bool,
    pub show_transcription_complete: bool,
    pub show_meeting_reminders: bool,
    pub show_system_errors: bool,
    pub respect_do_not_disturb: bool,
    pub notification_sound: bool,
    pub meeting_reminder_primary_min: u32,
    pub meeting_reminder_secondary_min: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecretsStore {
    pub transcription_api_key: Option<String>,
    pub summary_api_key: Option<String>,
    pub license_key: Option<String>,
    #[serde(default)]
    pub gateway_tokens: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub provider_api_keys: std::collections::HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageInfo {
    pub recordings_path: String,
    pub used_bytes: u64,
    pub free_bytes: Option<u64>,
    pub recording_file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledModelInfo {
    pub name: String,
    pub size_bytes: u64,
    pub valid_ggml: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhisperReadiness {
    pub status: String,
    pub binary_exists: bool,
    pub binary_path: String,
    pub model_exists: bool,
    pub model_valid_ggml: bool,
    pub model_path: String,
    pub model_size_bytes: u64,
    pub installed_models: Vec<InstalledModelInfo>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledGgufModel {
    pub name: String,
    pub size_bytes: u64,
    pub valid_gguf: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlamaReadiness {
    pub status: String,
    pub binary_exists: bool,
    pub binary_path: String,
    pub model_exists: bool,
    pub model_valid_gguf: bool,
    pub model_path: String,
    pub model_size_bytes: u64,
    pub installed_models: Vec<InstalledGgufModel>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiarizationReadiness {
    pub status: String,
    pub python_exists: bool,
    pub onnxruntime_available: bool,
    pub model_exists: bool,
    pub model_size_bytes: u64,
    pub python_path: String,
    pub model_path: String,
    pub threshold: f32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaStatus {
    pub running: bool,
    pub endpoint: String,
    pub models: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelReadiness {
    pub tier: String,
    pub model_id: String,
    pub provider: String,
    pub ready_locally: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub is_default: bool,
    pub is_input: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureCapability {
    pub live_audio_supported: bool,
    pub mic_devices: Vec<String>,
    pub system_devices: Vec<String>,
    #[serde(default)]
    pub mic_device_details: Vec<AudioDeviceInfo>,
    #[serde(default)]
    pub output_device_details: Vec<AudioDeviceInfo>,
    #[serde(default)]
    pub active_mic_device: Option<String>,
    pub status_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingDetectionState {
    pub enabled: bool,
    pub running: bool,
    pub detected_apps: Vec<String>,
    pub last_checked_at: Option<String>,
    pub auto_started_count: u32,
    pub pending_start_seconds: Option<u32>,
    pub pending_end_seconds: Option<u32>,
    pub status_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageStats {
    pub meeting_count: usize,
    pub total_recording_seconds: f64,
    pub meetings_with_transcript: usize,
    pub total_transcript_chars: usize,
    pub summaries_generated: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveJobState {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub stage: String,
    pub progress: u8,
    pub cancelled: bool,
    pub completed: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppData {
    pub ui_mode: UiMode,
    pub dark_mode: bool,
    pub onboarding_completed: bool,
    pub selected_meeting_id: Option<String>,
    pub selected_template_id: String,
    pub meetings: Vec<Meeting>,
    pub speaker_profiles: Vec<SpeakerProfile>,
    pub templates: Vec<SummaryTemplate>,
    pub general: GeneralConfig,
    pub recordings: RecordingsConfig,
    pub transcription: TranscriptionConfig,
    pub summary: SummaryConfig,
    pub pro: ProConfig,
    pub gateway: GatewayConfig,
    pub notifications: NotificationConfig,
}

pub fn redact_api_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }
    let prefix: String = chars[..3].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}••••{suffix}")
}

pub fn sanitize_log_text(input: &str, secrets: &SecretsStore) -> String {
    let mut out = input.to_string();
    for secret in [
        secrets.transcription_api_key.as_deref(),
        secrets.summary_api_key.as_deref(),
        secrets.license_key.as_deref(),
    ]
    .into_iter()
    .flatten()
    .chain(secrets.provider_api_keys.values().map(String::as_str))
    {
        let trimmed = secret.trim();
        if trimmed.len() >= 6 {
            out = out.replace(trimmed, "[REDACTED]");
        }
    }
    out
}

impl AppData {
    pub fn compute_usage_stats(&self) -> UsageStats {
        UsageStats {
            meeting_count: self.meetings.len(),
            total_recording_seconds: self
                .meetings
                .iter()
                .filter_map(|m| m.duration_seconds)
                .sum(),
            meetings_with_transcript: self
                .meetings
                .iter()
                .filter(|m| !m.segments.is_empty())
                .count(),
            total_transcript_chars: self
                .meetings
                .iter()
                .flat_map(|m| m.segments.iter())
                .map(|s| s.text.len())
                .sum(),
            summaries_generated: self.meetings.iter().filter(|m| m.summary.is_some()).count(),
        }
    }

    pub fn built_in_templates() -> Vec<SummaryTemplate> {
        vec![
            SummaryTemplate {
                id: "standard_meeting".into(),
                name: "Standard Meeting Notes".into(),
                description:
                    "A standard template for general meetings, focusing on key outcomes and actions."
                        .into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Summary".into(),
                        instruction:
                            "Provide a brief, one-paragraph executive summary of the entire meeting."
                                .into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Key Decisions".into(),
                        instruction: "List the most important decisions made during the meeting."
                            .into(),
                        format: "list".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Action Items".into(),
                        instruction: "List all assigned tasks with their owners and due date. Always add reference transcript segment and timestamp in the table.".into(),
                        format: "table".into(),
                        item_format: Some("| **Owner** | Task | Due | Reference Transcript Segment | Segment Time stamp |\n| --- | --- | --- | --- | --- |".into()),
                    },
                    TemplateSection {
                        title: "Discussion Highlights".into(),
                        instruction:
                            "Summarize the main topics of discussion, key arguments, and important insights."
                                .into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                ],
            },
            SummaryTemplate {
                id: "standard_meeting_lean".into(),
                name: "Standard Meeting Notes (Lean)".into(),
                description: "Concise executive summary, decisions, and action items with minimal prose.".into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Summary".into(),
                        instruction: "Two-sentence summary of the meeting outcome.".into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Action Items".into(),
                        instruction: "Assigned action items with owner, due date, and transcript timestamp.".into(),
                        format: "table".into(),
                        item_format: Some("| **Owner** | Task | Due | Reference |\n| --- | --- | --- | --- |".into()),
                    },
                ],
            },
            SummaryTemplate {
                id: "psychiatric_soap".into(),
                name: "Psychiatric Session Note (SOAP + AI Hybrid)".into(),
                description: "Structured clinical SOAP documentation covering Subjective, Objective, Assessment, and Plan.".into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Subjective".into(),
                        instruction: "Summarize patient-reported symptoms, mood, and interval history.".into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Objective".into(),
                        instruction: "List observable mental status findings and session observations.".into(),
                        format: "list".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Assessment".into(),
                        instruction: "Synthesize clinical impression and risk considerations.".into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Plan".into(),
                        instruction: "List treatment plan, follow-up actions, and medication/therapy notes.".into(),
                        format: "list".into(),
                        item_format: None,
                    },
                ],
            },
            SummaryTemplate {
                id: "daily_standup".into(),
                name: "Daily Standup".into(),
                description: "Time-boxed daily updates for engineering/product teams.".into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Date".into(),
                        instruction: "YYYY-MM-DD".into(),
                        format: "string".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Attendees".into(),
                        instruction: "List of participants present".into(),
                        format: "list".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Yesterday".into(),
                        instruction: "What I completed yesterday (short bullets)".into(),
                        format: "table".into(),
                        item_format: Some("| **Owner** | **Completed Work** |\n| --- | --- |".into()),
                    },
                    TemplateSection {
                        title: "Today".into(),
                        instruction: "Planned work for today (short bullets)".into(),
                        format: "table".into(),
                        item_format: Some("| **Owner** | **Planned Work** |\n| --- | --- |".into()),
                    },
                    TemplateSection {
                        title: "Blockers".into(),
                        instruction: "Any impediments and owner if known".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Owner** | **Blocker** | Impact |\n| --- | --- | --- |".into(),
                        ),
                    },
                    TemplateSection {
                        title: "Notes".into(),
                        instruction: "Optional quick notes or announcements".into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                ],
            },
            SummaryTemplate {
                id: "project_sync".into(),
                name: "Project Sync / Status Update".into(),
                description:
                    "Weekly or bi-weekly project status meeting focusing on milestones and risks."
                        .into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Meeting Date & Time".into(),
                        instruction: "Date, start/end time, facilitator name".into(),
                        format: "string".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Attendees".into(),
                        instruction: "List attendees and their roles".into(),
                        format: "list".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Milestones & Status".into(),
                        instruction: "Current milestones with status and estimated completion date"
                            .into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Milestone** | **Status** | **ETA** |\n| --- | --- | --- |".into(),
                        ),
                    },
                    TemplateSection {
                        title: "Progress Summary".into(),
                        instruction:
                            "Short paragraph summarizing progress since last sync meeting".into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Top Risks & Mitigations".into(),
                        instruction:
                            "List top risks with impact level, mitigation plan, and owner".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Risk** | **Impact** | **Mitigation** | **Owner** |\n| --- | --- | --- | --- |"
                                .into(),
                        ),
                    },
                    TemplateSection {
                        title: "Key Decisions".into(),
                        instruction:
                            "Decisions made in this meeting with rationale and timestamp".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Decision** | **Rationale** | **Timestamp** |\n| --- | --- | --- |"
                                .into(),
                        ),
                    },
                    TemplateSection {
                        title: "Action Items".into(),
                        instruction: "Tasks with owners, due dates, priority, and status".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Owner** | **Task** | **Due Date** | **Priority** | **Status** |\n| --- | --- | --- | --- | --- |"
                                .into(),
                        ),
                    },
                    TemplateSection {
                        title: "Related Documents".into(),
                        instruction: "Links to relevant documents, tickets, or designs discussed"
                            .into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Document Title** | **URL** | **Type** |\n| --- | --- | --- |"
                                .into(),
                        ),
                    },
                ],
            },
            SummaryTemplate {
                id: "retrospective".into(),
                name: "Retrospective (Agile)".into(),
                description: "Sprint retrospective template for continuous improvement.".into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Sprint".into(),
                        instruction: "Sprint name/number and date range".into(),
                        format: "string".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Attendance".into(),
                        instruction: "List of participants".into(),
                        format: "list".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Start Doing".into(),
                        instruction: "Actions or experiments to start next sprint".into(),
                        format: "table".into(),
                        item_format: Some("| **Idea** | **Proposer** |\n| --- | --- |".into()),
                    },
                    TemplateSection {
                        title: "Stop Doing".into(),
                        instruction: "Practices to stop".into(),
                        format: "table".into(),
                        item_format: Some("| **Practice** | **Reason** |\n| --- | --- |".into()),
                    },
                    TemplateSection {
                        title: "Continue Doing".into(),
                        instruction: "Practices to continue".into(),
                        format: "table".into(),
                        item_format: Some("| **Practice** | **Notes** |\n| --- | --- |".into()),
                    },
                    TemplateSection {
                        title: "Action Items".into(),
                        instruction: "Concrete experiments with owners and success metrics".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Owner** | **Task** | **Due Date** | **Success Metric** |\n| --- | --- | --- | --- |"
                                .into(),
                        ),
                    },
                    TemplateSection {
                        title: "Notes & Votes".into(),
                        instruction: "Summary and top-voted items".into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                ],
            },
            SummaryTemplate {
                id: "sales_marketing_client_call".into(),
                name: "Client / Sales Meeting".into(),
                description: "Capture client goals, deliverables, and next steps.".into(),
                built_in: true,
                sections: vec![
                    TemplateSection {
                        title: "Meeting Metadata".into(),
                        instruction: "Date, time, location/modality, account manager".into(),
                        format: "string".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Attendees".into(),
                        instruction: "Client and vendor attendees with roles".into(),
                        format: "list".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Client Goals & Success Criteria".into(),
                        instruction:
                            "What the client wants to achieve and how success will be measured"
                                .into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Agreed Deliverables".into(),
                        instruction: "Deliverables, owners, and due dates".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Deliverable** | **Owner** | **Due Date** |\n| --- | --- | --- |"
                                .into(),
                        ),
                    },
                    TemplateSection {
                        title: "Commercial Terms Discussed".into(),
                        instruction: "Pricing, SLAs, payment terms or contract items discussed"
                            .into(),
                        format: "paragraph".into(),
                        item_format: None,
                    },
                    TemplateSection {
                        title: "Risks & Concerns".into(),
                        instruction: "Client concerns, blockers, or escalation items".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Concern** | **Impact** | **Owner** |\n| --- | --- | --- |".into(),
                        ),
                    },
                    TemplateSection {
                        title: "Next Steps".into(),
                        instruction: "Actions, owners, and due dates".into(),
                        format: "table".into(),
                        item_format: Some(
                            "| **Owner** | **Action** | **Due Date** |\n| --- | --- | --- |".into(),
                        ),
                    },
                ],
            },
        ]
    }

    pub fn default_with_recordings_dir(recordings_location: String) -> Self {
        let sample_meeting = Meeting {
            id: "mtg-sample-01".into(),
            title: "Sample Product Sync".into(),
            created_at: "2026-12-17 09:30".into(),
            duration_seconds: Some(125.0),
            status: MeetingStatus::Completed,
            engine_used: "Parakeet ONNX (Local Pro)".into(),
            model_used: "parakeet-tdt-0.6b-v3-int8".into(),
            audio_path: None,
            audio_size_bytes: None,
            audio_sample_rate: None,
            audio_channels: None,
            audio_bit_depth: None,
            audio_codec: None,
            audio_modified_at: None,
            audio_url: None,
            transcription_note: None,
            diarized: true,
            segments: vec![
                TranscriptSegment {
                    id: 1,
                    timestamp: "00:00".into(),
                    audio_start_time: 0.0,
                    audio_end_time: 18.0,
                    speaker_key: "SPEAKER_00".into(),
                    speaker_name: "Host".into(),
                    text: "Welcome everyone. Let's review our Q1 milestones and confirm the local transcription defaults.".into(),
                    confidence: 0.97,
                    hand_edited_speaker: true,
                },
                TranscriptSegment {
                    id: 2,
                    timestamp: "00:19".into(),
                    audio_start_time: 19.0,
                    audio_end_time: 48.0,
                    speaker_key: "SPEAKER_01".into(),
                    speaker_name: "Maya Chen".into(),
                    text: "Decision: keep Parakeet INT8 as the default local model and verify speaker rename preservation on re-transcription.".into(),
                    confidence: 0.95,
                    hand_edited_speaker: false,
                },
                TranscriptSegment {
                    id: 3,
                    timestamp: "00:49".into(),
                    audio_start_time: 49.0,
                    audio_end_time: 85.0,
                    speaker_key: "SPEAKER_02".into(),
                    speaker_name: "Daniel Park".into(),
                    text: "Action item: I will export the updated meeting notes to Markdown and test the local gateway API on port 9876 by Friday.".into(),
                    confidence: 0.96,
                    hand_edited_speaker: false,
                },
            ],
            summary: None,
        };

        Self {
            ui_mode: UiMode::Simple,
            dark_mode: false,
            onboarding_completed: true,
            selected_meeting_id: Some(sample_meeting.id.clone()),
            selected_template_id: "standard_meeting".into(),
            meetings: vec![sample_meeting],
            speaker_profiles: vec![
                SpeakerProfile {
                    id: "prof-0".into(),
                    speaker_key: "SPEAKER_00".into(),
                    display_name: "Host".into(),
                    role: "Local Microphone".into(),
                    color_idx: 0,
                    sample_count: 1,
                    last_seen: "2026-12-17 09:30".into(),
                    embedding: Vec::new(),
                },
                SpeakerProfile {
                    id: "prof-1".into(),
                    speaker_key: "SPEAKER_01".into(),
                    display_name: "Maya Chen".into(),
                    role: "Product Lead".into(),
                    color_idx: 1,
                    sample_count: 14,
                    last_seen: "2026-12-17 09:30".into(),
                    embedding: Vec::new(),
                },
                SpeakerProfile {
                    id: "prof-2".into(),
                    speaker_key: "SPEAKER_02".into(),
                    display_name: "Daniel Park".into(),
                    role: "Systems Engineer".into(),
                    color_idx: 2,
                    sample_count: 19,
                    last_seen: "2026-12-17 09:30".into(),
                    embedding: Vec::new(),
                },
            ],
            templates: Self::built_in_templates(),
            general: GeneralConfig {
                notifications_enabled: true,
                recordings_location,
                auto_delete_days: None,
            },
            recordings: RecordingsConfig {
                floating_pill_enabled: true,
                floating_vertical: "top".into(),
                floating_horizontal: "center".into(),
                custom_shortcut: "Cmd+Shift+R".into(),
                auto_record_start_enabled: false,
                auto_record_start_delay_seconds: AUTO_RECORD_START_DEFAULT_SECS,
                auto_record_end_enabled: false,
                auto_record_end_delay_seconds: AUTO_RECORD_END_DEFAULT_SECS,
                check_interval_seconds: 5,
                ignored_apps: DEFAULT_IGNORED_APPS
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
                save_audio_recordings: true,
                recording_start_notification: true,
                default_mic_device: "System Default Microphone".into(),
                teams_on_manual_start: false,
                default_system_device: "System Default Output".into(),
            },
            transcription: {
                let w_dir = crate::whisper::default_whisper_models_dir();
                let w_model = crate::whisper::default_whisper_model_name(&w_dir);
                TranscriptionConfig {
                    provider: "Local Whisper".into(),
                    model: w_model,
                    model_tier: "Compact".into(),
                    whisper_binary_path: crate::whisper::default_whisper_binary_path(),
                    whisper_models_dir: w_dir,
                    custom_endpoint: "http://localhost:8178/v1".into(),
                    language: "English".into(),
                    has_api_key: false,
                    api_key_masked: String::new(),
                    vad_sample_rate: VAD_SAMPLE_RATE_DEFAULT,
                    vad_pre_roll_ms: VAD_PRE_ROLL_MS_DEFAULT,
                    vad_redemption_ms: VAD_REDEMPTION_MS_DEFAULT,
                    vad_threshold: 0.50,
                    loudness_target_lufs: LOUDNESS_TARGET_LUFS_DEFAULT,
                    loudness_batch_samples: LOUDNESS_BATCH_SAMPLES_DEFAULT,
                    aec_enabled: true,
                    noise_suppression: true,
                    loudness_normalizer: true,
                    true_peak_limiter: true,
                    custom_words_enabled: true,
                    custom_words_threshold: CUSTOM_WORDS_THRESHOLD_DEFAULT,
                    custom_words: vec![
                        CustomWord {
                            term: "parakeet".into(),
                            replacement: "Parakeet".into(),
                            case_sensitive: false,
                        },
                        CustomWord {
                            term: "silero".into(),
                            replacement: "Silero VAD".into(),
                            case_sensitive: false,
                        },
                        CustomWord {
                            term: "wespeaker".into(),
                            replacement: "WeSpeaker".into(),
                            case_sensitive: false,
                        },
                    ],
                    initial_prompt: "Technical engineering and product sync meeting.".into(),
                }
            },
            summary: SummaryConfig {
                auto_summary: true,
                summary_language: "English".into(),
                quick_languages: default_quick_languages(),
                provider: "Built-in AI (Local LLM)".into(),
                model: crate::llm::default_gguf_model_name(),
                light_model: default_light_model(),
                llama_binary_path: crate::llm::default_llama_binary_path(),
                llama_models_dir: crate::llm::default_llama_models_dir(),
                ollama_endpoint: "http://localhost:11434".into(),
                custom_endpoint: "http://localhost:8178/v1".into(),
                has_api_key: false,
                api_key_masked: String::new(),
                custom_prompt: String::new(),
                cancel_drain_timeout_secs: SUMMARY_CANCEL_DRAIN_SECS,
                connected_providers: default_connected_providers(),
            },
            pro: ProConfig {
                diarization_enabled: true,
                diarization_mode: "channel".into(),
                local_speaker_label: "Host".into(),
                diarization_python_path: crate::diarize::default_diarization_python_path(),
                diarization_model_path: crate::diarize::default_diarization_model_path(),
                diarization_threshold: crate::diarize::default_diarization_threshold(),
                live_precompute: true,
                auto_match_profiles: true,
                preserve_hand_labels_on_retranscribe: true,
                meeting_detection_enabled: true,
                has_license_key: false,
                license_key_masked: String::new(),
                license_status: "Local Build (No vendor license emulated)".into(),
                license_generated_on: "Local build".into(),
                license_activated_on: "Not activated".into(),
                license_expiry: "N/A (Independent recreation)".into(),
                license_unlocked: true,
            },
            gateway: GatewayConfig {
                enabled: false,
                port: 9876,
                lan_bind: false,
                webhooks_enabled: false,
                webhook_allowlist: "http://127.0.0.1:5678/webhook".into(),
                pairing_window_active: false,
                pairing_code: "MNP-4829".into(),
                keys: vec![GatewayKey {
                    id: "key-1".into(),
                    name: "Local AI Assistant (MCP)".into(),
                    token_preview: "mnp_live_9f3a••••c71e".into(),
                    scopes: vec![
                        "meetings:read".into(),
                        "transcripts:read".into(),
                        "summaries:write".into(),
                    ],
                    enabled: true,
                    created_at: "2026-12-10 11:20".into(),
                }],
                audit_log: vec![AuditEntry {
                    timestamp: "2026-12-17 10:05:12".into(),
                    consumer: "Local AI Assistant (MCP)".into(),
                    method: "GET".into(),
                    path: "/v1/meetings".into(),
                    status: 200,
                }],
            },
            notifications: NotificationConfig {
                show_recording_started: true,
                show_recording_stopped: true,
                show_recording_paused: true,
                show_recording_resumed: false,
                show_transcription_complete: true,
                show_meeting_reminders: true,
                show_system_errors: true,
                respect_do_not_disturb: true,
                notification_sound: true,
                meeting_reminder_primary_min: 15,
                meeting_reminder_secondary_min: 5,
            },
        }
    }
}

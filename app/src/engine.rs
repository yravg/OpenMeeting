use crate::audio::{
    enumerate_input_devices, enumerate_output_devices, probe_audio_metadata, transcribe_audio_file,
};
use crate::models::*;
use crate::whisper::{transcribe_with_local_whisper, verify_ggml_model};
use chrono::Local;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DATA_DIR_NAME: &str = "ai.openmeeting.app";
pub const LEGACY_DATA_DIR_NAME: &str = "pro.meetily.rebuild";
pub const LEGACY_DATA_DIR_NAME_V1: &str = "pro.meetnote.rebuild";
pub const RUNTIME_DIR_NAME: &str = "OpenMeeting";
pub const LEGACY_RUNTIME_DIR_NAME: &str = "MeetilyProRebuild";

/// Computes `<home>/Library/Application Support` on macOS (or OS data dir elsewhere)
/// dynamically from `dirs::home_dir()`, never from a literal user path.
pub fn app_support_base_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            return home.join("Library").join("Application Support");
        }
    }
    dirs::data_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn copy_dir_contents(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("create_dir_all failed: {e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("read_dir failed: {e}"))?;
    for entry in entries.flatten() {
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_contents(&sp, &dp)?;
        } else if !dp.exists() {
            fs::copy(&sp, &dp).map_err(|e| format!("copy {} failed: {e}", sp.display()))?;
        }
    }
    Ok(())
}

/// Resolves `<base_dir>/ai.openmeeting.app` and migrates any existing legacy data directory
/// (`pro.meetily.rebuild` or `pro.meetnote.rebuild`) on first launch without losing data,
/// rewriting internal paths and enforcing `0o600` permissions on `secrets.json`.
pub fn resolve_and_migrate_data_dir(base_dir: &Path) -> PathBuf {
    let target = base_dir.join(DATA_DIR_NAME);
    let legacy_candidates = [
        base_dir.join(LEGACY_DATA_DIR_NAME),
        base_dir.join(LEGACY_DATA_DIR_NAME_V1),
    ];

    if !state_file_path(&target).exists() {
        for legacy in &legacy_candidates {
            if legacy.exists() {
                let moved = if !target.exists() {
                    fs::rename(legacy, &target).is_ok()
                } else {
                    false
                };
                let migrated = moved || copy_dir_contents(legacy, &target).is_ok();
                if migrated {
                    let legacy_str = legacy.to_string_lossy().to_string();
                    let target_str = target.to_string_lossy().to_string();
                    let legacy_rt = base_dir
                        .join(LEGACY_RUNTIME_DIR_NAME)
                        .to_string_lossy()
                        .to_string();
                    let target_rt = base_dir
                        .join(RUNTIME_DIR_NAME)
                        .to_string_lossy()
                        .to_string();
                    let st_path = state_file_path(&target);
                    if let Ok(bytes) = fs::read(&st_path) {
                        if let Ok(mut data) = serde_json::from_slice::<AppData>(&bytes) {
                            if data.general.recordings_location.starts_with(&legacy_str) {
                                data.general.recordings_location = data
                                    .general
                                    .recordings_location
                                    .replacen(&legacy_str, &target_str, 1);
                            }
                            rewrite_runtime_paths(&mut data, &legacy_rt, &target_rt);
                            if let Ok(updated) = serde_json::to_vec_pretty(&data) {
                                let _ = atomic_write_bytes(&st_path, &updated);
                            }
                        }
                    }
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let sec = secrets_file_path(&target);
                        if sec.exists() {
                            let _ = fs::set_permissions(&sec, fs::Permissions::from_mode(0o600));
                        }
                    }
                    break;
                }
            }
        }
    }
    let _ = fs::create_dir_all(&target);
    target
}

/// Resolves `<base_dir>/OpenMeeting` and moves any legacy `<base_dir>/MeetilyProRebuild`
/// runtime directory (whisper, llama, venv, models, fixtures) into it on first launch
/// without losing data.
pub fn resolve_and_migrate_runtime_dir(base_dir: &Path) -> PathBuf {
    let target = base_dir.join(RUNTIME_DIR_NAME);
    let legacy = base_dir.join(LEGACY_RUNTIME_DIR_NAME);
    if legacy.exists() {
        if !target.exists() {
            if fs::rename(&legacy, &target).is_err() {
                let _ = copy_dir_contents(&legacy, &target);
            }
        } else if !target.join("models").exists() && legacy.join("models").exists() {
            let _ = copy_dir_contents(&legacy, &target);
        }
    }
    target
}

pub fn default_runtime_dir() -> PathBuf {
    resolve_and_migrate_runtime_dir(&app_support_base_dir())
}

fn rewrite_runtime_paths(data: &mut AppData, from: &str, to: &str) {
    for field in [
        &mut data.transcription.whisper_binary_path,
        &mut data.transcription.whisper_models_dir,
        &mut data.summary.llama_binary_path,
        &mut data.summary.llama_models_dir,
        &mut data.pro.diarization_python_path,
        &mut data.pro.diarization_model_path,
    ] {
        if field.starts_with(from) {
            *field = field.replacen(from, to, 1);
        }
    }
}

pub fn resolve_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("MEETNOTE_DATA_DIR") {
        let p = PathBuf::from(override_dir);
        let _ = fs::create_dir_all(&p);
        return p;
    }
    let base = app_support_base_dir();
    let _ = resolve_and_migrate_runtime_dir(&base);
    resolve_and_migrate_data_dir(&base)
}

pub fn default_recordings_dir(data_dir: &Path) -> PathBuf {
    let rec = data_dir.join("recordings");
    let _ = fs::create_dir_all(&rec);
    rec
}

pub fn state_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("state.json")
}

pub fn secrets_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets.json")
}

/// Builds a `Command` with Python/virtualenv environment variables stripped so an unrelated
/// parent `PYTHONHOME`, `PYTHONPATH`, `PYTHONSTARTUP`, or `VIRTUAL_ENV` (e.g. from pyenv,
/// conda, or an activated shell venv) can never break bundled or configured helpers.
pub fn sanitized_helper_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONSTARTUP")
        .env_remove("VIRTUAL_ENV")
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONUTF8", "1");
    cmd
}

/// Logs the full raw helper output under `<log_dir>/logs/helper_errors.log` (when provided)
/// and returns a concise, single-line user-visible error string (< 240 chars) with all raw
/// Python tracebacks and startup path dumps stripped.
pub fn format_concise_helper_error(
    prefix: &str,
    raw_detail: &str,
    log_dir: Option<&Path>,
) -> String {
    if let Some(dir) = log_dir {
        let trimmed = raw_detail.trim();
        if !trimmed.is_empty() {
            let log_folder = dir.join("logs");
            if fs::create_dir_all(&log_folder).is_ok() {
                let log_file = log_folder.join("helper_errors.log");
                if let Ok(mut f) = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log_file)
                {
                    use std::io::Write;
                    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
                    let _ = writeln!(f, "[{ts}] {prefix}\n{trimmed}\n---");
                }
            }
        }
    }

    let is_python_noise = |line: &str| -> bool {
        let t = line.trim();
        let low = t.to_lowercase();
        t.is_empty()
            || low.starts_with("traceback (most recent call last)")
            || low.starts_with("file \"")
            || low.starts_with("python path configuration:")
            || low.starts_with("current thread 0x")
            || low.starts_with("pythonhome =")
            || low.starts_with("pythonpath =")
            || low.starts_with("program name =")
            || low.starts_with("isolated =")
            || low.starts_with("environment =")
            || low.starts_with("user site =")
            || low.starts_with("safe_path =")
            || low.starts_with("import site =")
            || low.starts_with("is in build tree =")
            || low.starts_with("stdlib dir =")
            || low.starts_with("sys._base_executable =")
            || low.starts_with("sys.base_prefix =")
            || low.starts_with("sys.base_exec_prefix =")
            || low.starts_with("sys.platlibdir =")
            || low.starts_with("sys.executable =")
            || low.starts_with("sys.prefix =")
            || low.starts_with("sys.exec_prefix =")
            || low.starts_with("sys.path =")
            || t == "["
            || t == "]"
            || t.starts_with("'/")
            || t.starts_with("^")
            || t.starts_with("~")
    };

    let clean_lines: Vec<&str> = raw_detail
        .lines()
        .map(str::trim)
        .filter(|l| !is_python_noise(l))
        .collect();

    // Prefer a specific exception/fatal error line if present, otherwise the last clean line
    let cause = clean_lines
        .iter()
        .rev()
        .find(|l| {
            l.contains("Error:")
                || l.contains("Exception:")
                || l.contains("Fatal Python error:")
                || l.contains("No module named")
        })
        .or_else(|| clean_lines.last())
        .copied()
        .unwrap_or("");

    let combined = if cause.is_empty() {
        prefix.trim().to_string()
    } else {
        format!("{}: {}", prefix.trim(), cause)
    };

    let single_line: String = combined.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX_LEN: usize = 220;
    if single_line.chars().count() > MAX_LEN {
        let mut s: String = single_line.chars().take(MAX_LEN - 1).collect();
        s.push('…');
        s
    } else {
        single_line
    }
}

pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json");
    let tmp = path.with_file_name(format!(".{fname}.{pid}.{seq}.tmp"));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("create tmp failed: {e}"))?;
        f.write_all(bytes)
            .map_err(|e| format!("write tmp failed: {e}"))?;
        f.sync_all().map_err(|e| format!("fsync tmp failed: {e}"))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("atomic rename failed: {e}")
    })?;
    Ok(())
}

/// Composes a single non-contradictory pipeline status note after BOTH transcription and
/// diarization have completed (used by import, recording, and re-transcription paths).
pub fn compose_pipeline_note(
    transcription_clause: &str,
    diarization_enabled: bool,
    diarization_outcome: Option<Result<&str, &str>>,
) -> String {
    let base = transcription_clause.trim().trim_end_matches('.');
    match diarization_outcome {
        Some(Ok(diar_ok)) => format!("{base}. {}.", diar_ok.trim().trim_end_matches('.')),
        Some(Err(diar_err)) => format!(
            "{base}. Speaker diarization did not run ({}); segments labeled Unattributed.",
            diar_err.trim().trim_end_matches('.')
        ),
        None => {
            if diarization_enabled {
                format!("{base}.")
            } else {
                format!(
                    "{base}. Speaker diarization is turned off in Settings; segments labeled Unattributed."
                )
            }
        }
    }
}

pub fn load_state_from_dir(data_dir: &Path) -> (AppData, SecretsStore) {
    let rec_dir = default_recordings_dir(data_dir);
    let secrets: SecretsStore = fs::read(secrets_file_path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();

    let mut data: AppData = fs::read(state_file_path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| {
            let mut d = AppData::default_with_recordings_dir(rec_dir.to_string_lossy().to_string());
            // Pre-generate a truthful deterministic template summary for the initial sample meeting
            if let Some(tpl) = d.templates.first().cloned() {
                if let Some(first) = d.meetings.first_mut() {
                    first.summary = Some(generate_template_summary(first, &tpl, &d.summary));
                }
            }
            d
        });

    data.recordings.clamp_auto_record_delays();
    sync_secret_flags(&mut data, &secrets);
    (data, secrets)
}

pub fn save_state_to_dir(
    data_dir: &Path,
    data: &AppData,
    secrets: &SecretsStore,
) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?;
    atomic_write_bytes(&state_file_path(data_dir), &json)?;

    let sec_path = secrets_file_path(data_dir);
    let sec_json = serde_json::to_vec_pretty(secrets).map_err(|e| e.to_string())?;
    atomic_write_bytes(&sec_path, &sec_json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&sec_path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn sync_secret_flags(data: &mut AppData, secrets: &SecretsStore) {
    if let Some(ref k) = secrets.transcription_api_key {
        let t = k.trim();
        data.transcription.has_api_key = !t.is_empty();
        data.transcription.api_key_masked = redact_api_key(t);
    } else {
        data.transcription.has_api_key = false;
        data.transcription.api_key_masked.clear();
    }

    if let Some(ref k) = secrets.summary_api_key {
        let t = k.trim();
        data.summary.has_api_key = !t.is_empty();
        data.summary.api_key_masked = redact_api_key(t);
    } else {
        data.summary.has_api_key = false;
        data.summary.api_key_masked.clear();
    }

    if let Some(ref k) = secrets.license_key {
        let t = k.trim();
        data.pro.has_license_key = !t.is_empty();
        data.pro.license_key_masked = redact_api_key(t);
        if !t.is_empty() {
            data.pro.license_status = "Local Build Key Saved (No vendor license emulated)".into();
        }
    } else {
        data.pro.has_license_key = false;
        data.pro.license_key_masked.clear();
        data.pro.license_status = "Local Build (No vendor license emulated)".into();
    }
}

pub fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Computes Levenshtein edit distance between two character slices.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    let m = av.len();
    let n = bv.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(av[i - 1] != bv[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

pub fn normalized_edit_distance(a: &str, b: &str) -> f32 {
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 0.0;
    }
    levenshtein(a, b) as f32 / max_len as f32
}

/// Applies custom-word fuzzy replacement using normalized Levenshtein distance `<= threshold`
/// (default `0.20` from `WhisperEngine::load_custom_words_config` at `0x100efba8c`).
pub fn apply_custom_words(text: &str, cfg: &TranscriptionConfig) -> String {
    if !cfg.custom_words_enabled || cfg.custom_words.is_empty() {
        return text.to_string();
    }
    let threshold = cfg.custom_words_threshold.clamp(0.0, 1.0);
    let mut result = String::with_capacity(text.len());
    let mut current_word = String::new();

    let flush_word = |word: &str, out: &mut String| {
        if word.is_empty() {
            return;
        }
        for cw in &cfg.custom_words {
            let term = cw.term.trim();
            let repl = cw.replacement.trim();
            if term.is_empty() || repl.is_empty() {
                continue;
            }
            let dist = if cw.case_sensitive {
                normalized_edit_distance(word, term)
            } else {
                normalized_edit_distance(&word.to_lowercase(), &term.to_lowercase())
            };
            if dist <= threshold {
                out.push_str(repl);
                return;
            }
        }
        out.push_str(word);
    };

    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            current_word.push(ch);
        } else {
            flush_word(&current_word, &mut result);
            current_word.clear();
            result.push(ch);
        }
    }
    flush_word(&current_word, &mut result);
    result
}

/// Generates a structured summary strictly following `template.sections`, their formats,
/// and their table headers (`item_format`). Clearly marks deterministic local output when
/// no live AI provider is configured.
pub fn generate_template_summary(
    meeting: &Meeting,
    template: &SummaryTemplate,
    summary_cfg: &SummaryConfig,
) -> SummaryRecord {
    let mut speakers: Vec<String> = Vec::new();
    for seg in &meeting.segments {
        let sp = crate::llm::normalize_speaker_name(&seg.speaker_name);
        if !speakers.contains(&sp) {
            speakers.push(sp);
        }
    }
    if speakers.is_empty() {
        speakers.push("Unattributed".into());
    }

    let decisions: Vec<&TranscriptSegment> = meeting
        .segments
        .iter()
        .filter(|s| {
            let l = s.text.to_lowercase();
            l.contains("decision")
                || l.contains("agree")
                || l.contains("confirm")
                || l.contains("lock")
        })
        .collect();

    let actions: Vec<&TranscriptSegment> = meeting
        .segments
        .iter()
        .filter(|s| {
            let l = s.text.to_lowercase();
            l.contains("action")
                || l.contains("will ")
                || l.contains("i'll")
                || l.contains("export")
                || l.contains("verify")
                || l.contains("test")
        })
        .collect();

    let is_deterministic = true;

    let mut md = String::new();
    md.push_str(&format!(
        "> **Deterministic Local Summary** — Structured directly from the `{}` template and transcript segments without an AI model (Language: {}).\n\n",
        template.name,
        summary_cfg.summary_language
    ));

    let dur_label = meeting
        .duration_seconds
        .map(format_duration)
        .unwrap_or_else(|| "Unknown duration".into());

    for sec in &template.sections {
        md.push_str(&format!("## {}\n", sec.title));
        let lower_title = sec.title.to_lowercase();
        match sec.format.as_str() {
            "string" => {
                md.push_str(&format!(
                    "{} — {} (Duration: {})\n\n",
                    meeting.created_at, meeting.title, dur_label
                ));
            }
            "list" => {
                if lower_title.contains("attend") {
                    for sp in &speakers {
                        md.push_str(&format!("- {sp}\n"));
                    }
                    md.push('\n');
                } else if lower_title.contains("decision") {
                    if decisions.is_empty() {
                        md.push_str("- No explicit decisions detected in transcript.\n\n");
                    } else {
                        for d in &decisions {
                            md.push_str(&format!(
                                "- [{}] {}: {}\n",
                                d.timestamp, d.speaker_name, d.text
                            ));
                        }
                        md.push('\n');
                    }
                } else if meeting.segments.is_empty() {
                    md.push_str("- No transcript segments available.\n\n");
                } else {
                    for seg in meeting.segments.iter().take(4) {
                        md.push_str(&format!(
                            "- [{}] {}: {}\n",
                            seg.timestamp, seg.speaker_name, seg.text
                        ));
                    }
                    md.push('\n');
                }
            }
            "table" => {
                let header = sec
                    .item_format
                    .as_deref()
                    .unwrap_or("| **Item** | **Owner** | **Notes** |\n| --- | --- | --- |");
                md.push_str(header);
                md.push('\n');
                let col_count = header
                    .lines()
                    .next()
                    .map(|l| l.matches('|').count().saturating_sub(1))
                    .unwrap_or(3);
                let rows: Vec<&TranscriptSegment> =
                    if lower_title.contains("action") || lower_title.contains("next") {
                        if actions.is_empty() {
                            meeting.segments.iter().take(2).collect()
                        } else {
                            actions.clone()
                        }
                    } else if lower_title.contains("decision") && !decisions.is_empty() {
                        decisions.clone()
                    } else {
                        meeting.segments.iter().take(3).collect()
                    };

                if rows.is_empty() {
                    let blanks = vec!["—"; col_count.max(2)].join(" | ");
                    md.push_str(&format!("| {blanks} |\n"));
                } else {
                    for row in rows {
                        let speaker = crate::llm::normalize_speaker_name(&row.speaker_name);
                        let snippet: String = row.text.chars().take(68).collect();
                        let line = match col_count {
                            2 => format!("| **{}** | {} ({}) |", speaker, snippet, row.timestamp),
                            3 => format!("| **{}** | {} | {} |", speaker, snippet, row.timestamp),
                            4 => format!(
                                "| **{}** | {} | TBD | {} |",
                                speaker, snippet, row.timestamp
                            ),
                            _ => format!(
                                "| **{}** | {} | TBD | \"{}\" | {} |",
                                speaker, snippet, snippet, row.timestamp
                            ),
                        };
                        md.push_str(&line);
                        md.push('\n');
                    }
                }
                md.push('\n');
            }
            _ => {
                if meeting.segments.is_empty() {
                    md.push_str(&format!(
                        "No transcript content yet for {} ({}).\n\n",
                        sec.title, sec.instruction
                    ));
                } else {
                    let excerpt: Vec<String> = meeting
                        .segments
                        .iter()
                        .take(2)
                        .map(|s| format!("{}: {}", s.speaker_name, s.text))
                        .collect();
                    md.push_str(&format!(
                        "{} ({}) — {} participant(s), duration {}. {}\n\n",
                        meeting.title,
                        sec.instruction,
                        speakers.len(),
                        dur_label,
                        excerpt.join(" ")
                    ));
                }
            }
        }
    }

    if !summary_cfg.custom_prompt.trim().is_empty() {
        md.push_str(&format!(
            "## Custom Prompt Applied\n> {}\n",
            summary_cfg.custom_prompt.trim()
        ));
    }

    SummaryRecord {
        template_id: template.id.clone(),
        template_name: template.name.clone(),
        provider: "Deterministic Local Summary".to_string(),
        model: "deterministic-template".to_string(),
        language: summary_cfg.summary_language.clone(),
        is_deterministic_local: is_deterministic,
        generation_source: "Deterministic Local Summary".to_string(),
        generation_duration_ms: Some(0),
        generated_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
        markdown: md.trim_end().to_string(),
    }
}

/// Applies re-transcription updates while preserving all `hand_edited_speaker` labels
/// (mirrors `snapshot_speaker_labels` at `0x10037c818` and `restore_speaker_labels` at `0x10037c120`).
pub fn apply_retranscription(
    meeting: &mut Meeting,
    provider: &str,
    model: &str,
    preserve_hand_labels: bool,
    transcription_cfg: &TranscriptionConfig,
) {
    let mut snapshot: HashMap<u64, (String, String)> = HashMap::new();
    if preserve_hand_labels {
        for seg in &meeting.segments {
            if seg.hand_edited_speaker {
                snapshot.insert(seg.id, (seg.speaker_key.clone(), seg.speaker_name.clone()));
            }
        }
    }

    meeting.engine_used = provider.to_string();
    meeting.model_used = model.to_string();

    for seg in &mut meeting.segments {
        seg.text = apply_custom_words(&seg.text, transcription_cfg);
        if let Some((key, name)) = snapshot.get(&seg.id) {
            seg.speaker_key = key.clone();
            seg.speaker_name = name.clone();
            seg.hand_edited_speaker = true;
        } else if !preserve_hand_labels {
            seg.speaker_key = "SPEAKER_00".into();
            seg.speaker_name = "Speaker 1".into();
            seg.hand_edited_speaker = false;
        }
    }
}

/// Copies/references a real audio file, probes its real container metadata (`ffprobe`/`afinfo`/`hound`),
/// runs real macOS Speech transcription + energy segmentation (300 ms pre-roll, 400 ms redemption),
/// and builds a truthful meeting without fabricating spoken dialogue.
pub fn inspect_and_create_imported_meeting(
    path: &Path,
    recordings_dir: &Path,
    data_dir: &Path,
    transcription_cfg: &TranscriptionConfig,
    diarized: bool,
) -> Result<Meeting, String> {
    let meta = probe_audio_metadata(path)?;
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid file name".to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);

    let now = Local::now();
    let id = format!("mtg-imp-{}", now.format("%Y%m%d%H%M%S%3f"));

    // Copy into recordings/imports/ so the loopback audio server always has a local playable copy
    let imports_dir = recordings_dir.join("imports");
    let _ = fs::create_dir_all(&imports_dir);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("wav");
    let local_copy = imports_dir.join(format!("{id}.{ext}"));
    let playable_path = if fs::copy(path, &local_copy).is_ok() {
        local_copy
    } else {
        path.to_path_buf()
    };

    // Transcribe using Local Whisper (default local-first) or optional Apple Speech
    let is_apple_optional = transcription_cfg.provider.starts_with("Apple Speech");
    let mut segments: Vec<TranscriptSegment> = Vec::new();
    let (engine_used, note) = if is_apple_optional {
        let report = transcribe_audio_file(
            &playable_path,
            data_dir,
            &transcription_cfg.language,
            transcription_cfg.vad_pre_roll_ms,
            transcription_cfg.vad_redemption_ms,
        );
        if report.used_speech_framework && !report.chunks.is_empty() {
            for (i, ch) in report.chunks.iter().enumerate() {
                segments.push(TranscriptSegment {
                    id: (i as u64) + 1,
                    timestamp: format_duration(ch.start_sec),
                    audio_start_time: ch.start_sec,
                    audio_end_time: ch.end_sec,
                    speaker_key: "UNATTRIBUTED".into(),
                    speaker_name: "Unattributed".into(),
                    text: apply_custom_words(&ch.text, transcription_cfg),
                    confidence: ch.confidence,
                    hand_edited_speaker: false,
                });
            }
            (
                "Apple Speech (Optional — may send audio to Apple)".into(),
                report.engine_note,
            )
        } else {
            (
                "Apple Speech (Optional — unavailable)".into(),
                report.engine_note,
            )
        }
    } else {
        match transcribe_with_local_whisper(
            &playable_path,
            data_dir,
            &transcription_cfg.whisper_binary_path,
            &transcription_cfg.whisper_models_dir,
            &transcription_cfg.model,
            &transcription_cfg.language,
        ) {
            Ok(report) => {
                for (i, ch) in report.chunks.iter().enumerate() {
                    segments.push(TranscriptSegment {
                        id: (i as u64) + 1,
                        timestamp: format_duration(ch.start_sec),
                        audio_start_time: ch.start_sec,
                        audio_end_time: ch.end_sec,
                        speaker_key: "UNATTRIBUTED".into(),
                        speaker_name: "Unattributed".into(),
                        text: apply_custom_words(&ch.text, transcription_cfg),
                        confidence: ch.confidence,
                        hand_edited_speaker: false,
                    });
                }
                (
                    format!("Local Whisper ({})", transcription_cfg.model),
                    report.engine_note,
                )
            }
            Err(err_msg) => {
                // Truthful error: never emit placeholder/template text as a transcript!
                ("Local Whisper (Unavailable)".into(), err_msg)
            }
        }
    };

    Ok(Meeting {
        id,
        title: stem.to_string(),
        created_at: now.format("%Y-%m-%d %H:%M").to_string(),
        duration_seconds: meta.duration_seconds,
        status: MeetingStatus::Completed,
        engine_used,
        model_used: transcription_cfg.model.clone(),
        audio_path: Some(playable_path.to_string_lossy().to_string()),
        audio_size_bytes: Some(meta.file_size_bytes),
        audio_sample_rate: meta.sample_rate,
        audio_channels: meta.channels,
        audio_bit_depth: meta.bit_depth,
        audio_codec: meta.codec,
        audio_modified_at: meta.modified_at,
        audio_url: None,
        transcription_note: Some(note),
        diarized,
        segments,
        summary: None,
    })
}

pub fn export_meeting_to_dir(
    meeting: &Meeting,
    format: &str,
    export_dir: &Path,
) -> Result<PathBuf, String> {
    fs::create_dir_all(export_dir).map_err(|e| format!("Cannot create export dir: {e}"))?;
    let safe_title: String = meeting
        .title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ext = match format {
        "json" => "json",
        "txt" => "txt",
        "srt" => "srt",
        "vtt" => "vtt",
        "pdf" => "pdf",
        "docx" => "docx",
        _ => "md",
    };
    let path = export_dir.join(format!("{safe_title}_{}.{ext}", meeting.id));

    let dur = meeting
        .duration_seconds
        .map(format_duration)
        .unwrap_or_else(|| "Unknown".into());

    let plain_text_body = || {
        let mut s = format!(
            "{}\nDate: {} | Duration: {} | Engine: {} ({})\n",
            meeting.title, meeting.created_at, dur, meeting.engine_used, meeting.model_used
        );
        if let Some(sum) = &meeting.summary {
            s.push_str(&format!(
                "\n--- SUMMARY ({} • {}) ---\n{}\n",
                sum.template_name, sum.model, sum.markdown
            ));
        }
        s.push_str("\n--- TRANSCRIPT ---\n");
        for seg in &meeting.segments {
            s.push_str(&format!(
                "[{}] {}: {}\n",
                seg.timestamp,
                crate::llm::normalize_speaker_name(&seg.speaker_name),
                seg.text
            ));
        }
        s
    };

    if ext == "pdf" {
        let tmp_txt = export_dir.join(format!(".{safe_title}_{}_pdf_src.txt", meeting.id));
        fs::write(&tmp_txt, plain_text_body().as_bytes())
            .map_err(|e| format!("Cannot write temp text for PDF: {e}"))?;
        let out = sanitized_helper_command("/usr/sbin/cupsfilter")
            .arg(&tmp_txt)
            .output()
            .map_err(|e| {
                let _ = fs::remove_file(&tmp_txt);
                format!("Failed to invoke /usr/sbin/cupsfilter: {e}")
            })?;
        let _ = fs::remove_file(&tmp_txt);
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "PDF export via cupsfilter failed (exit {:?}): {}",
                out.status.code(),
                err.trim()
            ));
        }
        if !out.stdout.starts_with(b"%PDF") {
            return Err("cupsfilter output did not begin with %PDF header".into());
        }
        atomic_write_bytes(&path, &out.stdout)?;
        return Ok(path);
    }

    if ext == "docx" {
        let tmp_txt = export_dir.join(format!(".{safe_title}_{}_docx_src.txt", meeting.id));
        fs::write(&tmp_txt, plain_text_body().as_bytes())
            .map_err(|e| format!("Cannot write temp text for DOCX: {e}"))?;
        let out = sanitized_helper_command("/usr/bin/textutil")
            .args(["-convert", "docx", "-output"])
            .arg(&path)
            .arg(&tmp_txt)
            .output()
            .map_err(|e| {
                let _ = fs::remove_file(&tmp_txt);
                format!("Failed to invoke /usr/bin/textutil: {e}")
            })?;
        let _ = fs::remove_file(&tmp_txt);
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "DOCX export via textutil failed (exit {:?}): {}",
                out.status.code(),
                err.trim()
            ));
        }
        let bytes = fs::read(&path).map_err(|e| format!("DOCX output unreadable: {e}"))?;
        if !bytes.starts_with(b"PK") {
            return Err("textutil output did not begin with PK (DOCX/ZIP) header".into());
        }
        return Ok(path);
    }

    let content = match ext {
        "json" => serde_json::to_string_pretty(meeting).map_err(|e| e.to_string())?,
        "txt" => plain_text_body(),
        "srt" | "vtt" => crate::subtitles::render(&meeting.segments, ext == "vtt")?,
        _ => {
            let mut s = format!(
                "# {}\n\n- **Date:** {}\n- **Duration:** {}\n- **Transcription:** {} (`{}`)\n- **Diarization:** {}\n\n",
                meeting.title,
                meeting.created_at,
                dur,
                meeting.engine_used,
                meeting.model_used,
                if meeting.diarized { "Enabled" } else { "Off" }
            );
            if let Some(sum) = &meeting.summary {
                s.push_str(&format!(
                    "## AI Summary ({} — {})\n\n{}\n\n",
                    sum.template_name, sum.model, sum.markdown
                ));
            }
            s.push_str("## Transcript\n\n");
            if meeting.segments.is_empty() {
                s.push_str("_No transcript segments recorded._\n");
            } else {
                for seg in &meeting.segments {
                    s.push_str(&format!(
                        "- **[{}] {}:** {}\n",
                        seg.timestamp, seg.speaker_name, seg.text
                    ));
                }
            }
            s
        }
    };

    atomic_write_bytes(&path, content.as_bytes())?;
    Ok(path)
}

pub fn copy_to_system_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        let mut child = Command::new("pbcopy")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to launch pbcopy: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("Failed to write clipboard: {e}"))?;
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("pbcopy exited with non-zero status".into())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = text;
        Err("Clipboard copy is only implemented on macOS".into())
    }
}

pub fn compute_storage_info(recordings_path: &str) -> StorageInfo {
    let path = Path::new(recordings_path);
    let mut used_bytes = 0u64;
    let mut file_count = 0usize;

    fn walk(dir: &Path, used: &mut u64, count: &mut usize) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    walk(&p, used, count);
                } else if let Ok(m) = entry.metadata() {
                    *used += m.len();
                    *count += 1;
                }
            }
        }
    }
    if path.exists() {
        walk(path, &mut used_bytes, &mut file_count);
    }

    let free_bytes = Command::new("df")
        .arg("-k")
        .arg(if path.exists() { path } else { Path::new("/") })
        .output()
        .ok()
        .and_then(|o| {
            let txt = String::from_utf8_lossy(&o.stdout);
            let line = txt.lines().nth(1)?;
            let cols: Vec<&str> = line.split_whitespace().collect();
            cols.get(3)?.parse::<u64>().ok().map(|kb| kb * 1024)
        });

    StorageInfo {
        recordings_path: recordings_path.to_string(),
        used_bytes,
        free_bytes,
        recording_file_count: file_count,
    }
}

pub fn check_model_readiness(whisper_models_dir: &Path) -> Vec<ModelReadiness> {
    let check = |tier: &str, model_id: &str, provider: &str| {
        let path = whisper_models_dir.join(model_id);
        match verify_ggml_model(&path) {
            Ok(sz) => ModelReadiness {
                tier: tier.into(),
                model_id: model_id.into(),
                provider: provider.into(),
                ready_locally: true,
                note: format!("Verified GGML ({:.1} MB)", sz as f64 / (1024.0 * 1024.0)),
            },
            Err(_) => ModelReadiness {
                tier: tier.into(),
                model_id: model_id.into(),
                provider: provider.into(),
                ready_locally: false,
                note: "Not downloaded in models folder".into(),
            },
        }
    };
    vec![
        check("Lightning", "ggml-tiny.en.bin", "Local Whisper"),
        check("Compact", "ggml-base.en.bin", "Local Whisper"),
        check("Precise", "ggml-large-v3-turbo.bin", "Local Whisper"),
    ]
}

// CoreAudio can block indefinitely while a Bluetooth device changes state.
// Never wait for it when building an IPC response. Keep one scan in flight.
fn cached_audio_devices(refresh: bool) -> Option<(Vec<AudioDeviceInfo>, Vec<AudioDeviceInfo>)> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Scan {
        pending: bool,
        completed: Option<Instant>,
        devices: Option<(Vec<AudioDeviceInfo>, Vec<AudioDeviceInfo>)>,
    }
    static CACHE: OnceLock<Mutex<Scan>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut scan = cache.lock().ok()?;
    if refresh {
        scan.completed = None;
        scan.devices = None;
    }
    if !scan.pending
        && scan
            .completed
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
    {
        scan.pending = true;
        std::thread::spawn(move || {
            let devices = (enumerate_input_devices(), enumerate_output_devices());
            if let Ok(mut scan) = cache.lock() {
                scan.devices = Some(devices);
                scan.completed = Some(Instant::now());
                scan.pending = false;
            }
        });
    }
    scan.devices.clone()
}

pub fn refresh_audio_devices() {
    let _ = cached_audio_devices(true);
}

pub fn probe_capture_capability(active_mic_device: Option<String>) -> CaptureCapability {
    let devices = cached_audio_devices(false);
    let scanning = devices.is_none();
    let (mic_device_details, output_device_details) = devices.unwrap_or_default();
    let mic_devices: Vec<String> = mic_device_details.iter().map(|d| d.name.clone()).collect();
    let system_devices: Vec<String> = output_device_details
        .iter()
        .map(|d| d.name.clone())
        .collect();
    let has_mic = mic_devices
        .iter()
        .any(|name| name != "Microsoft Teams Audio");
    let active_desc = active_mic_device
        .as_deref()
        .map(|d| format!(" Active capture device: {d}."))
        .unwrap_or_default();
    CaptureCapability {
        live_audio_supported: has_mic,
        mic_devices,
        system_devices,
        mic_device_details,
        output_device_details,
        active_mic_device,
        status_message: if scanning {
            "Checking audio devices in the background. You can still use saved meetings.".into()
        } else if has_mic {
            format!(
                "Microphone detected.{active_desc} Choose Record Teams + Mic for both sources. Check for a signal from each side before continuing."
            )
        } else {
            "No cpal microphone input device detected on this host. Connect an audio input or grant Microphone permission in System Settings > Privacy & Security > Microphone.".into()
        },
    }
}

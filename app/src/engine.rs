use crate::models::*;
use chrono::Local;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DATA_DIR_NAME: &str = "pro.meetily.rebuild";
pub const LEGACY_DATA_DIR_NAME: &str = "pro.meetnote.rebuild";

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

/// Resolves `<base_dir>/pro.meetily.rebuild` and migrates any existing
/// `<base_dir>/pro.meetnote.rebuild` folder on first launch without losing data,
/// enforcing `0o600` permissions on `secrets.json`.
pub fn resolve_and_migrate_data_dir(base_dir: &Path) -> PathBuf {
    let target = base_dir.join(DATA_DIR_NAME);
    let legacy = base_dir.join(LEGACY_DATA_DIR_NAME);

    if legacy.exists()
        && !state_file_path(&target).exists()
        && copy_dir_contents(&legacy, &target).is_ok()
    {
        // Update recordings_location if it pointed inside legacy dir
        let legacy_str = legacy.to_string_lossy().to_string();
        let target_str = target.to_string_lossy().to_string();
        let st_path = state_file_path(&target);
        if let Ok(bytes) = fs::read(&st_path) {
            if let Ok(mut data) = serde_json::from_slice::<AppData>(&bytes) {
                if data.general.recordings_location.starts_with(&legacy_str) {
                    data.general.recordings_location =
                        data.general
                            .recordings_location
                            .replacen(&legacy_str, &target_str, 1);
                    if let Ok(updated) = serde_json::to_vec_pretty(&data) {
                        let _ = atomic_write_bytes(&st_path, &updated);
                    }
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
    }
    let _ = fs::create_dir_all(&target);
    target
}

pub fn resolve_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("MEETNOTE_DATA_DIR") {
        let p = PathBuf::from(override_dir);
        let _ = fs::create_dir_all(&p);
        return p;
    }
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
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

pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("write tmp failed: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("atomic rename failed: {e}"))?;
    Ok(())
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
        if !speakers.contains(&seg.speaker_name) {
            speakers.push(seg.speaker_name.clone());
        }
    }
    if speakers.is_empty() {
        speakers.push("Unassigned".into());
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

    let is_deterministic = !summary_cfg.has_api_key
        && matches!(
            summary_cfg.provider.as_str(),
            "Built-in AI"
                | "Hosted AI"
                | "OpenAI"
                | "Claude"
                | "Groq"
                | "OpenRouter"
                | "Custom"
                | "Ollama"
        );

    let mut md = String::new();
    if is_deterministic {
        md.push_str(&format!(
            "> **Deterministic Local Template Summary** — No live AI provider is currently connected for `{}` (`{}`). Structured directly from the `{}` template and transcript segments (Language: {}).\n\n",
            summary_cfg.provider,
            summary_cfg.model,
            template.name,
            summary_cfg.summary_language
        ));
    }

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
                        let snippet: String = row.text.chars().take(68).collect();
                        let line = match col_count {
                            2 => format!("| **{}** | {} |", row.speaker_name, snippet),
                            3 => format!(
                                "| **{}** | {} | {} |",
                                row.speaker_name, snippet, row.timestamp
                            ),
                            4 => format!(
                                "| **{}** | {} | TBD | {} |",
                                row.speaker_name, snippet, row.timestamp
                            ),
                            _ => format!(
                                "| **{}** | {} | TBD | \"{}\" | {} |",
                                row.speaker_name, snippet, snippet, row.timestamp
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
        provider: summary_cfg.provider.clone(),
        model: summary_cfg.model.clone(),
        language: summary_cfg.summary_language.clone(),
        is_deterministic_local: is_deterministic,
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

/// Probes real audio file duration using macOS `afinfo` if available.
pub fn probe_audio_duration_seconds(path: &Path) -> Option<f64> {
    let out = Command::new("afinfo").arg(path).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("estimated duration:") {
            let num = rest.split_whitespace().next()?;
            if let Ok(secs) = num.parse::<f64>() {
                if secs.is_finite() && secs >= 0.0 {
                    return Some(secs);
                }
            }
        }
    }
    None
}

/// Inspects a real file on disk and builds a truthful imported meeting entry without
/// fabricating duration or spoken transcript lines.
pub fn inspect_and_create_imported_meeting(
    path: &Path,
    provider: &str,
    model: &str,
    diarized: bool,
) -> Result<Meeting, String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("Cannot read file {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Selected path is not a file: {}", path.display()));
    }
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid file name".to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let duration_seconds = probe_audio_duration_seconds(path);
    let now = Local::now();
    let id = format!("mtg-imp-{}", now.format("%Y%m%d%H%M%S%3f"));

    Ok(Meeting {
        id,
        title: stem.to_string(),
        created_at: now.format("%Y-%m-%d %H:%M").to_string(),
        duration_seconds,
        status: MeetingStatus::Completed,
        engine_used: provider.to_string(),
        model_used: model.to_string(),
        audio_path: Some(path.to_string_lossy().to_string()),
        audio_size_bytes: Some(meta.len()),
        diarized,
        segments: Vec::new(),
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
        _ => "md",
    };
    let path = export_dir.join(format!("{safe_title}_{}.{ext}", meeting.id));

    let dur = meeting
        .duration_seconds
        .map(format_duration)
        .unwrap_or_else(|| "Unknown".into());

    let content = match ext {
        "json" => serde_json::to_string_pretty(meeting).map_err(|e| e.to_string())?,
        "txt" => {
            let mut s = format!(
                "{}\nDate: {} | Duration: {} | Engine: {} ({})\n\n--- TRANSCRIPT ---\n",
                meeting.title, meeting.created_at, dur, meeting.engine_used, meeting.model_used
            );
            for seg in &meeting.segments {
                s.push_str(&format!(
                    "[{}] {}: {}\n",
                    seg.timestamp, seg.speaker_name, seg.text
                ));
            }
            if let Some(sum) = &meeting.summary {
                s.push_str(&format!(
                    "\n--- SUMMARY ({}) ---\n{}\n",
                    sum.template_name, sum.markdown
                ));
            }
            s
        }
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

pub fn check_model_readiness(data_dir: &Path) -> Vec<ModelReadiness> {
    let models_dir = data_dir.join("models");
    let check = |tier: &str, model_id: &str, provider: &str| {
        let ready = models_dir.join(model_id).exists();
        ModelReadiness {
            tier: tier.into(),
            model_id: model_id.into(),
            provider: provider.into(),
            ready_locally: ready,
            note: if ready {
                "Installed locally".into()
            } else {
                "Not downloaded in local models folder".into()
            },
        }
    };
    vec![
        check(
            "Lightning",
            "parakeet-tdt-0.6b-v3-int8",
            "Parakeet ONNX (Local Pro)",
        ),
        check("Compact", "ggml-small.bin", "Whisper (Local)"),
        check("Precise", "ggml-large-v3-turbo.bin", "Whisper (Local)"),
    ]
}

pub fn probe_capture_capability() -> CaptureCapability {
    // Truthful report: this rebuild does not link a CoreAudio/ScreenCaptureKit capture engine yet,
    // so live audio capture is explicitly marked unsupported rather than simulated.
    CaptureCapability {
        live_audio_supported: false,
        mic_devices: vec!["System Default Microphone".into()],
        system_devices: vec!["System Default Output".into()],
        status_message: "Live audio capture backend is not linked in this build. You can still create meetings, take live notes, edit transcripts, import real audio files, and export.".into(),
    }
}

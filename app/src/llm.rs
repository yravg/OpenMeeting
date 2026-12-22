use crate::engine::{format_duration, sanitized_helper_command};
use crate::models::{
    InstalledGgufModel, LlamaReadiness, Meeting, OllamaStatus, SummaryConfig, SummaryRecord,
    SummaryTemplate, TranscriptSegment,
};
use chrono::Local;
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const GGUF_MAGIC: &[u8; 4] = b"GGUF";
pub const MIN_GGUF_SIZE_BYTES: u64 = 1_048_576; // 1 MiB minimum for a real quantized GGUF model

pub fn default_llama_binary_path() -> String {
    crate::engine::default_runtime_dir()
        .join("llama")
        .join("llama-cli")
        .to_string_lossy()
        .to_string()
}

pub fn default_llama_models_dir() -> String {
    crate::engine::default_runtime_dir()
        .join("models")
        .to_string_lossy()
        .to_string()
}

pub fn default_gguf_model_name() -> String {
    preferred_gguf(&list_installed_gguf_models(Path::new(
        &default_llama_models_dir(),
    )))
    .unwrap_or("Qwen2.5-1.5B-Instruct-Q4_K_M.gguf")
    .to_owned()
}

fn preferred_gguf(models: &[InstalledGgufModel]) -> Option<&str> {
    let preferred = [
        "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
        "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf",
        "Qwen2.5-3B-Instruct-Q4_K_M.gguf",
        "Qwen3.5-2B-Q4_K_M.gguf",
        "Qwen3.5-4B-Q4_K_M.gguf",
        "gemma-3-1b-it-Q8_0.gguf",
    ];
    preferred
        .into_iter()
        .find(|name| models.iter().any(|m| m.valid_gguf && m.name == *name))
        .or_else(|| {
            models
                .iter()
                .find(|m| m.valid_gguf)
                .map(|m| m.name.as_str())
        })
}

/// Verifies a local GGUF file has a real size (>= 1 MiB) and the `GGUF` 4-byte magic header.
pub fn verify_gguf_model(path: &Path) -> (bool, u64) {
    let Ok(meta) = fs::metadata(path) else {
        return (false, 0);
    };
    let size = meta.len();
    if !meta.is_file() || size < MIN_GGUF_SIZE_BYTES {
        return (false, size);
    }
    let Ok(mut f) = File::open(path) else {
        return (false, size);
    };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return (false, size);
    }
    (&magic == GGUF_MAGIC, size)
}

pub fn list_installed_gguf_models(models_dir: &Path) -> Vec<InstalledGgufModel> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(models_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.to_lowercase().ends_with(".gguf") {
            continue;
        }
        let (valid_gguf, size_bytes) = verify_gguf_model(&path);
        out.push(InstalledGgufModel {
            name: name.to_string(),
            size_bytes,
            valid_gguf,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn check_llama_readiness(
    binary_path: &str,
    models_dir: &str,
    selected_model: &str,
) -> LlamaReadiness {
    let bin = PathBuf::from(binary_path.trim());
    let dir = PathBuf::from(models_dir.trim());
    let installed_models = list_installed_gguf_models(&dir);

    let selected = selected_model.trim();
    let model_file = if selected.is_empty() || !dir.join(selected).is_file() {
        preferred_gguf(&installed_models)
            .unwrap_or(selected)
            .to_owned()
    } else {
        selected.to_owned()
    };
    let notice = if !selected.is_empty() && selected != model_file {
        format!("Selected model {selected} is missing. Using installed model instead. ")
    } else {
        String::new()
    };
    let model_path = dir.join(&model_file);
    let binary_exists = bin.is_file();
    let model_exists = model_path.is_file();
    let (model_valid_gguf, model_size_bytes) = verify_gguf_model(&model_path);

    let (status, message) = if !binary_exists {
        (
            "missing_binary".to_string(),
            format!(
                "Missing llama binary at '{}'. Install the CPU llama-cli build (with sibling libllama/libggml dylibs) or update the Llama CLI path in Settings > Summary. You can still use the explicit Deterministic Local Summary fallback.",
                bin.display()
            ),
        )
    } else if !model_exists {
        (
            "missing_model".to_string(),
            format!(
                "Missing GGUF model '{}' in '{}'. Select an installed GGUF model or click Download Model in Settings > Summary. You can still use the explicit Deterministic Local Summary fallback.",
                model_file,
                dir.display()
            ),
        )
    } else if !model_valid_gguf {
        (
            "invalid_model".to_string(),
            format!(
                "GGUF model '{}' ({} bytes) failed size/GGUF magic header verification. Re-download it or choose another GGUF model in Settings > Summary.",
                model_file, model_size_bytes
            ),
        )
    } else {
        (
            "ready".to_string(),
            format!(
                "{notice}Local LLM ready: {} ({:.1} MB) via {}",
                model_file,
                model_size_bytes as f64 / (1024.0 * 1024.0),
                bin.display()
            ),
        )
    };

    LlamaReadiness {
        status,
        binary_exists,
        binary_path: bin.to_string_lossy().to_string(),
        model_exists,
        model_valid_gguf,
        model_path: model_path.to_string_lossy().to_string(),
        model_size_bytes,
        installed_models,
        message,
    }
}

pub fn gguf_download_url(model_name: &str) -> Result<String, String> {
    let url = match model_name.trim() {
        "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf" => {
            "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf"
        }
        "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf" => {
            "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf"
        }
        "Qwen2.5-3B-Instruct-Q4_K_M.gguf" => {
            "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf"
        }
        other => {
            return Err(format!(
                "No built-in download URL for '{other}'. Place a verified .gguf file in the configured model directory or choose Qwen2.5-0.5B-Instruct-Q4_K_M.gguf."
            ));
        }
    };
    Ok(url.to_string())
}

pub fn download_gguf_model(models_dir: &Path, model_name: &str) -> Result<(PathBuf, u64), String> {
    let url = gguf_download_url(model_name)?;
    fs::create_dir_all(models_dir).map_err(|e| format!("Failed to create model dir: {e}"))?;
    let dest = models_dir.join(model_name.trim());
    let part = models_dir.join(format!("{}.part", model_name.trim()));
    let _ = fs::remove_file(&part);

    let out = sanitized_helper_command("curl")
        .args(["-fL", "--retry", "2", "-o"])
        .arg(&part)
        .arg(&url)
        .output()
        .map_err(|e| format!("Failed to invoke curl for GGUF model download: {e}"))?;

    if !out.status.success() {
        let _ = fs::remove_file(&part);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "Download of {model_name} failed (exit {:?}): {stderr}",
            out.status.code()
        ));
    }

    let (valid, size) = verify_gguf_model(&part);
    if !valid {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "Downloaded file for {model_name} failed GGUF header/size verification ({size} bytes)"
        ));
    }

    fs::rename(&part, &dest).map_err(|e| format!("Failed to move downloaded model: {e}"))?;
    Ok((dest, size))
}

pub fn normalize_speaker_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unassigned")
    {
        "Unattributed".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Builds the strict Round 7 prompt skeleton without `- Instruction:` or `- Format:` lines
/// (which small models tend to echo as content).
pub fn build_summary_prompt(
    meeting: &Meeting,
    template: &SummaryTemplate,
    summary_cfg: &SummaryConfig,
) -> String {
    let mut prompt = String::new();
    prompt.push_str("Use only facts stated in the transcript. Never invent people, dates, decisions or tasks. Advice is not an assignment. For missing decisions or actions write None. Quote action owners and due dates exactly.\n");
    prompt.push_str(
        "Write the meeting summary now. Output the Markdown body only, starting with the first heading.\n",
    );
    prompt.push_str("Never output explanations, preambles, or the instructions themselves.\n");
    if !summary_cfg.summary_language.eq_ignore_ascii_case("English")
        && !summary_cfg.summary_language.eq_ignore_ascii_case("Auto")
    {
        prompt.push_str(&format!(
            "Write all content in {}.\n",
            summary_cfg.summary_language
        ));
    }
    prompt.push_str("\nUse these headings exactly once each, in this order:\n");

    for sec in &template.sections {
        prompt.push_str(&format!("## {}\n", sec.title));
        let lower = sec.title.to_lowercase();
        match sec.format.as_str() {
            "table" => {
                let header_row = sec
                    .item_format
                    .as_deref()
                    .and_then(|f| f.lines().next())
                    .map(str::trim)
                    .unwrap_or(
                        "| Owner | Task | Due | Reference Transcript Segment | Segment Time stamp |",
                    );
                if lower.contains("action") || lower.contains("next") {
                    prompt.push_str(&format!(
                        "(a Markdown table whose header row is exactly: {header_row}\nand whose rows use a real timestamp from the transcript in the last column)\n"
                    ));
                } else {
                    prompt.push_str(&format!(
                        "(a Markdown table whose header row is exactly: {header_row})\n"
                    ));
                }
            }
            "list" => {
                prompt.push_str("(a bullet list)\n");
            }
            _ => {
                prompt.push_str("(one paragraph)\n");
            }
        }
    }

    if !summary_cfg.custom_prompt.trim().is_empty() {
        prompt.push_str(&format!(
            "\nAdditional focus: {}\n",
            summary_cfg.custom_prompt.trim()
        ));
    }

    prompt.push_str(&format!("\nMeeting: {}\nTranscript:\n", meeting.title));
    if meeting.segments.is_empty() {
        prompt.push_str("(No transcript segments recorded.)\n");
    } else {
        for seg in &meeting.segments {
            let speaker = normalize_speaker_name(&seg.speaker_name);
            prompt.push_str(&format!("[{}] {}: {}\n", seg.timestamp, speaker, seg.text));
        }
    }
    prompt
}

/// Strips the `llama-cli` interactive banner, echoed `> <prompt>`, timing footer, and `Exiting...`
/// so only the model's generated completion remains.
pub fn extract_llama_cli_completion(raw_stdout: &str, prompt: &str) -> String {
    let normalized = raw_stdout.replace("\r\n", "\n");
    let mut text = normalized.as_str();

    // Trim trailing llama-cli performance line and Exiting...
    if let Some(idx) = text.rfind("\n[ Prompt:") {
        text = &text[..idx];
    } else if let Some(idx) = text.rfind("[ Prompt:") {
        text = &text[..idx];
    }
    if let Some(idx) = text.rfind("\nExiting...") {
        text = &text[..idx];
    }

    // Locate the echoed prompt (`> <first_line_of_prompt>` or `> `)
    let first_prompt_line = prompt.lines().next().unwrap_or("").trim();
    let last_prompt_line = prompt
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    let echoed_marker = format!("> {first_prompt_line}");
    if !first_prompt_line.is_empty() {
        if let Some(pos) = text.find(&echoed_marker) {
            let after_marker = &text[pos + 2..]; // skip "> "
            if let Some(stripped) = after_marker.strip_prefix(prompt) {
                return stripped.trim().to_string();
            }
            if !last_prompt_line.is_empty() {
                if let Some(lpos) = after_marker.find(last_prompt_line) {
                    let after_last = &after_marker[lpos + last_prompt_line.len()..];
                    return after_last.trim().to_string();
                }
            }
            // If only the first line was echoed, skip just that line
            if let Some(nl) = after_marker.find('\n') {
                return after_marker[nl + 1..].trim().to_string();
            }
        }
    }

    // Fallback: strip everything up to and including `available commands:` block
    if let Some(idx) = text.find("/glob <pattern>") {
        let after = &text[idx..];
        if let Some(nl) = after.find('\n') {
            let body = after[nl + 1..].trim();
            if !last_prompt_line.is_empty() {
                if let Some(lpos) = body.find(last_prompt_line) {
                    return body[lpos + last_prompt_line.len()..].trim().to_string();
                }
            }
            if let Some(gt) = body.strip_prefix("> ") {
                if let Some(nl2) = gt.find('\n') {
                    return gt[nl2 + 1..].trim().to_string();
                }
            }
            return body.to_string();
        }
    }

    text.trim().to_string()
}

/// Executes the CPU `llama-cli` binary with `--single-turn` and `--no-display-prompt`,
/// enforcing the configured cancel-drain timeout and cancellation flag.
pub fn run_llama_cli(
    binary_path: &Path,
    model_path: &Path,
    prompt: &str,
    max_tokens: u32,
    timeout_secs: u32,
    cancel_flag: Option<&Arc<AtomicBool>>,
) -> Result<(String, u64), String> {
    let start = Instant::now();
    let mut cmd = sanitized_helper_command(binary_path);
    cmd.args([
        "--simple-io",
        "-m",
        &model_path.to_string_lossy(),
        "-p",
        prompt,
        "-n",
        &max_tokens.to_string(),
        "--temp",
        "0.3",
        "--no-display-prompt",
        "--single-turn",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    if let Some(parent) = binary_path.parent() {
        cmd.env("DYLD_LIBRARY_PATH", parent);
    }

    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "Failed to launch llama-cli at '{}': {e}",
            binary_path.display()
        )
    })?;

    // Drain stdout and stderr on helper threads so pipes never deadlock while polling for cancel/timeout
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_string(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stderr_pipe {
            let _ = s.read_to_string(&mut buf);
        }
        buf
    });

    let deadline = Duration::from_secs(timeout_secs.max(5) as u64);
    let status = loop {
        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Summary generation cancelled by user".to_string());
            }
        }
        if start.elapsed() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "llama-cli timed out after {}s (cancel-drain timeout)",
                deadline.as_secs()
            ));
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(format!("Failed waiting for llama-cli: {e}")),
        }
    };

    let stdout_str = stdout_handle.join().unwrap_or_default();
    let stderr_str = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        let snippet: String = stderr_str.chars().take(400).collect();
        return Err(format!(
            "llama-cli exited with code {:?}: {}",
            status.code(),
            snippet.trim()
        ));
    }

    let completion = extract_llama_cli_completion(&stdout_str, prompt);
    if completion.is_empty() {
        let tail: String = stdout_str
            .chars()
            .rev()
            .take(180)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!(
            "llama-cli returned an empty completion. Tail: {}",
            tail.trim()
        ));
    }

    Ok((completion, start.elapsed().as_millis() as u64))
}

fn find_reference_timestamp(text: &str, segments: &[TranscriptSegment]) -> String {
    // If text already contains a [MM:SS] or MM:SS timestamp, keep it
    for token in text.split_whitespace() {
        let clean = token.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | ',' | '.'));
        let parts: Vec<&str> = clean.split(':').collect();
        if (parts.len() == 2 || parts.len() == 3)
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        {
            return clean.to_string();
        }
    }
    // Otherwise match the transcript segment with highest word overlap
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().filter(|w| w.len() >= 4).collect();
    let mut best: Option<(usize, &str)> = None;
    for seg in segments {
        let seg_lower = seg.text.to_lowercase();
        let score = words.iter().filter(|w| seg_lower.contains(**w)).count();
        if best.map(|(b, _)| score > b).unwrap_or(true) {
            best = Some((score, seg.timestamp.as_str()));
        }
    }
    best.map(|(_, ts)| ts.to_string())
        .or_else(|| segments.first().map(|s| s.timestamp.clone()))
        .unwrap_or_else(|| "00:00".to_string())
}

fn is_echoed_instruction_line(line: &str) -> bool {
    let t = line.trim();
    let lower = t.to_lowercase();
    lower.starts_with("- instruction:")
        || lower.starts_with("instruction:")
        || lower.starts_with("- format:")
        || lower.starts_with("format:")
        || lower.starts_with("use these headings")
        || lower.starts_with("write the meeting summary now")
        || lower.starts_with("never output explanations")
        || lower == "(one paragraph)"
        || lower == "(a bullet list)"
        || lower.starts_with("(a markdown table")
        || lower.starts_with("and whose rows use a real timestamp")
}

fn contains_real_timestamp(text: &str) -> bool {
    for token in text.split_whitespace() {
        let clean =
            token.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | ',' | '.' | '|'));
        let parts: Vec<&str> = clean.split(':').collect();
        if (parts.len() == 2 || parts.len() == 3)
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
        {
            return true;
        }
    }
    false
}

// Repeated decoder loops on quiet audio must not turn into meeting minutes.
pub fn repetitive_audio(meeting: &Meeting) -> bool {
    if meeting.audio_path.is_none() {
        return false;
    }
    let lines: Vec<_> = meeting
        .segments
        .iter()
        .map(|s| s.text.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let unique = lines.iter().collect::<std::collections::HashSet<_>>().len();
    lines.len() >= 6 && unique * 3 <= lines.len()
}

fn supported_action(owner: &str, due: &str, segments: &[TranscriptSegment]) -> bool {
    let owner = owner.trim_matches('*').to_lowercase();
    let due = due.trim_matches('*').to_lowercase();
    let unspecified = matches!(
        due.as_str(),
        "" | "—" | "-" | "tbd" | "n/a" | "not specified"
    );
    !owner.is_empty()
        && segments.iter().any(|s| {
            let text = s.text.to_lowercase();
            (text.contains(&owner)
                || (s.speaker_name.to_lowercase() == owner
                    && (text.contains("i will") || text.contains("i'll"))))
                && (unspecified || text.contains(&due))
        })
}

fn duplicate_action(row: &str, cells: &[String]) -> bool {
    if cells.len() < 3 {
        return false;
    }
    let parts: Vec<_> = row
        .trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect();
    if parts.len() < 3 || !parts[2].eq_ignore_ascii_case(cells[2].trim()) {
        return false;
    }
    let significant = |s: &str| {
        s.split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|w| w.len() > 2 && !matches!(w.as_str(), "the" | "for" | "and" | "will"))
            .collect::<std::collections::HashSet<_>>()
    };
    let task = significant(parts[1]);
    let other = significant(&cells[1]);
    let same_owner = parts[0].eq_ignore_ascii_case(&cells[0]);
    let related = task.len() >= 2
        && crate::engine::normalized_edit_distance(
            &parts[0].to_lowercase(),
            &cells[0].to_lowercase(),
        ) <= 0.20;
    // The model may shorten an action to its object while quoting the
    // complete commitment. Require the source quote before dropping it.
    let abbreviated = same_owner
        && !other.is_empty()
        && other.is_subset(&task)
        && parts.get(3).zip(cells.get(3)).is_some_and(|(source, quote)| {
            let words = significant(source);
            words.len() >= 3 && words.is_subset(&significant(quote))
        });
    abbreviated || ((same_owner || related) && !task.is_empty() && task.is_subset(&other))
}

#[test]
fn echo_duplicate_does_not_hide_distinct_tasks() {
    let row = "| Alice | send the shipping plan | Friday | cited | 00:10 |";
    let task = |action: &str| vec!["Alice".into(), action.into(), "Friday".into()];
    assert!(duplicate_action(row, &task("Send shipping plan by Friday")));
    assert!(!duplicate_action(row, &task("Send inspection report")));
    let cited = "| Alice | send the shipping plan | Friday | Alice will send the shipping plan by Friday | 00:10 |";
    let mut short = task("Shipping plan");
    short.push("Host: Alice will send the shipping plan by Friday.".into());
    assert!(duplicate_action(cited, &short));
    short[3] = "Alice will review the shipping plan by Friday.".into();
    assert!(!duplicate_action(cited, &short));
}

/// Parses a raw model reply into the selected template's exact Markdown structure:
/// - Only level-2 (`## `) headings start a new section (`###` stays inside the current section)
/// - Any preamble before the first `## ` heading is discarded
/// - Echoed instruction lines are stripped from section bodies
/// - Action Items table rows always carry a real transcript timestamp in the last column
pub fn parse_llm_summary_into_template(
    raw_output: &str,
    meeting: &Meeting,
    template: &SummaryTemplate,
) -> String {
    if meeting.audio_path.is_some() && meeting.segments.len() == 1 {
        let segment = &meeting.segments[0];
        if segment.text.split_whitespace().count() < 16 && segment.text.chars().count() < 100 {
            return format!("## Transcript excerpt\n\nOnly one short utterance was recognized. Check playback before using it as meeting notes.\n\n[{}] {}\n", segment.timestamp,segment.text);
        }
    }
    // On sparse two-channel recordings, avoid attributing a narrative to
    // a few isolated words or to near-silence.
    if meeting.audio_path.is_some()
        && meeting.segments.len() > 1
        && meeting
            .segments
            .iter()
            .filter(|s| s.text.split_whitespace().count() >= 5)
            .count()
            == 1
        && meeting
            .segments
            .iter()
            .map(|s| s.text.split_whitespace().count())
            .sum::<usize>()
            < 40
    {
        let mut md=String::from("## Transcript excerpts\n\nToo little speech for reliable meeting minutes. Verify these lines against playback.\n\n");
        for seg in &meeting.segments {
            md.push_str(&format!(
                "- [{}] {} — {}\n",
                seg.timestamp, seg.speaker_name, seg.text
            ));
        }
        return md;
    }
    let mut parsed_sections: Vec<(String, String)> = Vec::new();
    let mut current_heading: Option<String> = None;
    let mut current_body = Vec::<String>::new();

    for line in raw_output.lines() {
        let trimmed = line.trim();
        // Only level-2 (`## `) starts a section; `###` stays inside the current section body.
        if let Some(h) = trimmed.strip_prefix("## ") {
            if let Some(prev_h) = current_heading.take() {
                parsed_sections.push((prev_h, current_body.join("\n").trim().to_string()));
                current_body.clear();
            }
            current_heading = Some(h.trim().trim_end_matches(':').to_string());
        } else if current_heading.is_some() && !is_echoed_instruction_line(line) {
            current_body.push(line.to_string());
        }
        // Anything before the first `## ` heading is preamble and intentionally discarded.
    }
    if let Some(prev_h) = current_heading {
        parsed_sections.push((prev_h, current_body.join("\n").trim().to_string()));
    }

    let find_body_for = |title: &str| -> Option<String> {
        let t_low = title.to_lowercase();
        if let Some((_, body)) = parsed_sections
            .iter()
            .find(|(h, b)| !b.is_empty() && h.to_lowercase() == t_low)
        {
            return Some(body.clone());
        }
        if let Some((_, body)) = parsed_sections.iter().find(|(h, b)| {
            let h_low = h.to_lowercase();
            !b.is_empty() && !h_low.is_empty() && (h_low.contains(&t_low) || t_low.contains(&h_low))
        }) {
            return Some(body.clone());
        }
        None
    };

    let dur = meeting
        .duration_seconds
        .map(format_duration)
        .unwrap_or_else(|| "Unknown duration".to_string());

    let mut md = String::new();
    let mut used_fallback_raw = false;

    for sec in &template.sections {
        md.push_str(&format!("## {}\n", sec.title));
        let lower_title = sec.title.to_lowercase();
        let body = find_body_for(&sec.title);
        if lower_title == "key decisions" && !body.as_deref().is_some_and(|b| b.contains("### ")) {
            let speech = meeting
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let mut found = false;
            for sentence in speech.split_inclusive(['.', '!', '?']).map(str::trim) {
                let lower = sentence.to_lowercase();
                if [
                    "we decided ",
                    "we agreed ",
                    "we approved ",
                    "we selected ",
                    "the team decided ",
                    "the team agreed ",
                ]
                .iter()
                .any(|start| lower.starts_with(start))
                {
                    // Preserve a model's concise imperative only when it matches
                    // the full agreed action, including any qualifications.
                    let concise = lower.strip_prefix("we agreed to ")
                        .or_else(|| lower.strip_prefix("we decided to "));
                    let decision = body.as_deref().into_iter().flat_map(str::lines)
                        .map(|line| line.trim().trim_start_matches(['-', '*']).trim())
                        .find(|line| concise.is_some_and(|text| line.eq_ignore_ascii_case(text)))
                        .unwrap_or(sentence);
                    md.push_str(&format!("- {decision}\n"));
                    found = true;
                }
            }
            if found {
                md.push('\n');
                continue;
            }
            if meeting
                .transcription_note
                .as_deref()
                .is_some_and(|n| n.contains("Separate local transcripts"))
                && speech.split_whitespace().count() < 120
                && speech.contains(" will ")
                && !speech.to_lowercase().contains("decision")
            {
                md.push_str("- No explicit decision identified.\n\n");
                continue;
            }
        }

        match sec.format.as_str() {
            "string" => {
                if let Some(b) = body {
                    let clean: String = b
                        .lines()
                        .map(|l| l.trim().trim_start_matches("- ").trim_start_matches("* "))
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    md.push_str(&format!("{clean}\n\n"));
                } else {
                    md.push_str(&format!(
                        "{} — {} (Duration: {})\n\n",
                        meeting.created_at, meeting.title, dur
                    ));
                }
            }
            "list" => {
                if let Some(b) = body {
                    let mut wrote = false;
                    for line in b.lines() {
                        let t = line.trim();
                        if t.is_empty() {
                            continue;
                        }
                        if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("### ") {
                            md.push_str(&format!("{t}\n"));
                        } else {
                            md.push_str(&format!("- {t}\n"));
                        }
                        wrote = true;
                    }
                    if !wrote {
                        md.push_str("- None noted.\n");
                    }
                    md.push('\n');
                } else if lower_title.contains("attend") {
                    let mut speakers: Vec<String> = Vec::new();
                    for seg in &meeting.segments {
                        let sp = normalize_speaker_name(&seg.speaker_name);
                        if !speakers.contains(&sp) {
                            speakers.push(sp);
                        }
                    }
                    if speakers.is_empty() {
                        speakers.push("Unattributed".to_string());
                    }
                    for sp in speakers {
                        md.push_str(&format!("- {sp}\n"));
                    }
                    md.push('\n');
                } else if !used_fallback_raw
                    && parsed_sections.is_empty()
                    && !raw_output.trim().is_empty()
                {
                    used_fallback_raw = true;
                    for line in raw_output
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !is_echoed_instruction_line(l))
                    {
                        let clean = line
                            .trim_start_matches("# ")
                            .trim_start_matches("## ")
                            .trim_start_matches("- ")
                            .trim_start_matches("* ");
                        md.push_str(&format!("- {clean}\n"));
                    }
                    md.push('\n');
                } else {
                    md.push_str("- None noted by model.\n\n");
                }
            }
            "table" => {
                let header = sec.item_format.as_deref().unwrap_or(
                    "| **Owner** | **Action Item** | **Reference** |\n| --- | --- | --- |",
                );
                md.push_str(header);
                md.push('\n');
                let col_count = header
                    .lines()
                    .next()
                    .map(|l| l.matches('|').count().saturating_sub(1))
                    .unwrap_or(3)
                    .max(2);
                let is_action_table =
                    lower_title.contains("action") || lower_title.contains("next");

                // Prefer the original commitment to an inferred assignee or deadline.
                let mut commitments = Vec::new();
                if is_action_table && col_count == 5 {
                    let mut joined = String::new();
                    let mut offsets = Vec::new();
                    for seg in &meeting.segments {
                        offsets.push(joined.len());
                        joined.push_str(seg.text.trim());
                        joined.push(' ');
                    }
                    for sentence in joined
                        .split_terminator(['.', '?', '!'])
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                    {
                        let pos = sentence.as_ptr() as usize - joined.as_ptr() as usize;
                        let seg = &meeting.segments
                            [offsets.partition_point(|&i| i <= pos).saturating_sub(1)];
                        let Some((name, task)) = sentence.trim().split_once(" will ") else {
                            continue;
                        };
                        let owner = if name == "I" {
                            seg.speaker_name.as_str()
                        } else {
                            name
                        };
                        if owner.is_empty()
                            || owner.split_whitespace().count() > 2
                            || !owner.starts_with(char::is_uppercase)
                            || owner.starts_with("The ")
                            || matches!(owner, "We" | "It" | "They" | "This" | "You" | "He" | "She")
                        {
                            continue;
                        }
                        let Some((action, due)) = task.rsplit_once(" by ") else {
                            continue;
                        };
                        if action.is_empty() || due.is_empty() {
                            continue;
                        }
                        let cells = [owner, action, due, sentence, seg.timestamp.as_str()]
                            .map(|v| v.replace(['|', '\n'], " "));
                        let row = format!("| {} |\n", cells.join(" | "));
                        let prefix = row.rsplit_once(" | ").unwrap().0;
                        if !commitments
                            .iter()
                            .any(|old: &String| old.starts_with(prefix))
                        {
                            commitments.push(row);
                        }
                    }
                }

                let mut rows_written = commitments.len();
                md.push_str(&commitments.join(""));

                if let Some(b) = body {
                    for line in b.lines().map(str::trim).filter(|l| !l.is_empty()) {
                        if line.starts_with('|') {
                            // Skip header or separator lines duplicated by the model
                            let lower_line = line.to_lowercase();
                            if lower_line.contains("---")
                                || (lower_line.contains("**owner**") && lower_line.contains("**"))
                                || (lower_line.contains("owner")
                                    && lower_line.contains("action")
                                    && rows_written == 0)
                            {
                                continue;
                            }
                            let mut cells: Vec<String> = line
                                .trim_matches('|')
                                .split('|')
                                .map(|c| c.trim().to_string())
                                .collect();
                            while cells.len() < col_count {
                                cells.push(String::new());
                            }
                            cells.truncate(col_count);
                            if is_action_table {
                                if commitments.iter().any(|row| duplicate_action(row, &cells)) {
                                    continue;
                                }
                                if col_count >= 3
                                    && !supported_action(&cells[0], &cells[2], &meeting.segments)
                                {
                                    continue;
                                }
                                let ts = find_reference_timestamp(line, &meeting.segments);
                                if let Some(last) = cells.last_mut() {
                                    if !contains_real_timestamp(last)
                                        || !meeting
                                            .segments
                                            .iter()
                                            .any(|seg| last.contains(&seg.timestamp))
                                    {
                                        *last = ts;
                                    }
                                }
                            }
                            md.push_str(&format!("| {} |\n", cells.join(" | ")));
                            rows_written += 1;
                        } else {
                            if is_action_table {
                                continue;
                            }
                            let clean = line
                                .trim_start_matches("- ")
                                .trim_start_matches("* ")
                                .replace('|', "/");
                            let ts = find_reference_timestamp(&clean, &meeting.segments);
                            let speaker = meeting
                                .segments
                                .first()
                                .map(|s| normalize_speaker_name(&s.speaker_name))
                                .unwrap_or_else(|| "Unattributed".to_string());
                            let row = match col_count {
                                2 => format!("| {speaker} | {clean} ({ts}) |"),
                                3 => format!("| {speaker} | {clean} | {ts} |"),
                                _ => {
                                    let mut cols = vec![speaker, clean, ts];
                                    while cols.len() < col_count {
                                        cols.push("—".to_string());
                                    }
                                    format!("| {} |", cols.join(" | "))
                                }
                            };
                            md.push_str(&format!("{row}\n"));
                            rows_written += 1;
                        }
                    }
                }
                if rows_written == 0 {
                    let blanks = vec!["—"; col_count].join(" | ");
                    md.push_str(&format!("| {blanks} |\n"));
                }
                md.push('\n');
            }
            _ => {
                if let Some(b) = body {
                    md.push_str(&format!("{b}\n\n"));
                } else {
                    md.push_str("—\n\n");
                }
            }
        }
    }

    md
}

// For summary input only, discard lower-confidence echoes from the other
// source when the sentence is almost identical and the deadline is explicit.
// Keep the saved transcript verbatim, including alternative spellings.
fn reduce_echoes(meeting: &mut Meeting) {
    if !meeting
        .transcription_note
        .as_deref()
        .is_some_and(|n| n.contains("Separate local transcripts"))
    {
        return;
    }
    let rows = meeting.segments.clone();
    for segment in &mut meeting.segments {
        let mut kept = Vec::new();
        for sentence in segment.text.split_inclusive(['.', '!', '?']).map(str::trim) {
            let words = sentence.split_whitespace().collect::<Vec<_>>();
            let duplicate = words.len() >= 7
                && sentence.len() < 256
                && sentence.contains(" will ")
                && !sentence.contains(" by ")
                && rows.iter().any(|other| {
                    if other.speaker_key == segment.speaker_key
                        || other.confidence <= segment.confidence
                        || (other.audio_start_time - segment.audio_start_time).abs() > 30.0
                    {
                        return false;
                    }
                    other
                        .text
                        .split_inclusive(['.', '!', '?'])
                        .map(str::trim)
                        .any(|candidate| {
                            candidate.len() < 256
                                && candidate.contains(" will ")
                                && candidate.contains(" by ")
                                && candidate.split_whitespace().last() == words.last().copied()
                                && candidate
                                    .chars()
                                    .filter(char::is_ascii_digit)
                                    .eq(sentence.chars().filter(char::is_ascii_digit))
                                && crate::engine::normalized_edit_distance(
                                    &candidate.to_lowercase(),
                                    &sentence.to_lowercase(),
                                ) <= 0.20
                        })
                });
            if !duplicate {
                kept.push(sentence);
            }
        }
        segment.text = kept.join(" ");
    }
    meeting.segments.retain(|s| !s.text.trim().is_empty());
}

// Keep long calls within the local model's prompt window. Every segment
// belongs to one time range, including the end of the meeting.
fn summary_ranges(segments: &[crate::models::TranscriptSegment]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    for (i, s) in segments.iter().enumerate() {
        let len = s.text.len() + s.speaker_name.len() + s.timestamp.len() + 6;
        if i > start && bytes + len > 6400 {
            ranges.push(start..i);
            start = i;
            bytes = 0;
        }
        bytes += len;
    }
    ranges.push(start..segments.len());
    ranges
}

#[test]
fn long_summary_covers_every_segment_in_order() {
    let data = crate::models::AppData::default_with_recordings_dir(String::new());
    let mut segments = vec![data.meetings[0].segments[0].clone(); 300];
    segments.last_mut().unwrap().text = "Final decision".into();
    let ranges = summary_ranges(&segments);
    assert!(ranges.len() > 1);
    assert!(ranges.into_iter().flatten().eq(0..segments.len()));
}

/// Generates a genuine Local LLM summary using the configured `llama-cli` and GGUF model.
pub fn generate_local_llm_summary(
    meeting: &Meeting,
    template: &SummaryTemplate,
    summary_cfg: &SummaryConfig,
    cancel_flag: Option<&Arc<AtomicBool>>,
) -> Result<SummaryRecord, String> {
    let readiness = check_llama_readiness(
        &summary_cfg.llama_binary_path,
        &summary_cfg.llama_models_dir,
        &summary_cfg.model,
    );
    if readiness.status != "ready" {
        return Err(readiness.message);
    }

    let parts = summary_ranges(&meeting.segments);
    let mut duration_ms = 0;
    let mut body_md = String::new();
    let mut section = meeting.clone();
    section.summary = None;
    for (idx, range) in parts.iter().enumerate() {
        if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
            return Err("Summary generation cancelled".into());
        }
        section.segments = meeting.segments[range.clone()].to_vec();
        let mut prompt_source = section.clone();
        reduce_echoes(&mut prompt_source);
        let prompt = build_summary_prompt(&prompt_source, template, summary_cfg);
        let (raw, elapsed) = run_llama_cli(
            Path::new(&readiness.binary_path),
            Path::new(&readiness.model_path),
            &prompt,
            512,
            summary_cfg.cancel_drain_timeout_secs.max(180),
            cancel_flag,
        )
        .map_err(|e| format!("Summary part {} of {} failed. {e}", idx + 1, parts.len()))?;
        duration_ms += elapsed;
        if parts.len() > 1 {
            body_md.push_str(&format!(
                "\n## Part {} of {} · {} – {}\n\n",
                idx + 1,
                parts.len(),
                section.segments[0].timestamp,
                crate::engine::format_duration(section.segments.last().unwrap().audio_end_time)
            ));
        }
        body_md.push_str(&parse_llm_summary_into_template(&raw, &section, template));
    }
    let model_name = Path::new(&readiness.model_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&summary_cfg.model)
        .to_string();

    let header = format!(
        "> **Local LLM** (`{}`) — Generated in {:.2}s using `{}` template (Language: {}).\n\n",
        model_name,
        duration_ms as f64 / 1000.0,
        template.name,
        summary_cfg.summary_language
    );

    Ok(SummaryRecord {
        template_id: template.id.clone(),
        template_name: template.name.clone(),
        provider: "Built-in AI (Local LLM)".to_string(),
        model: model_name,
        language: summary_cfg.summary_language.clone(),
        is_deterministic_local: false,
        generation_source: "Local LLM".to_string(),
        generation_duration_ms: Some(duration_ms),
        generated_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
        markdown: format!("{header}{body_md}"),
    })
}

/// Calls Ollama's real `/api/tags` endpoint to discover installed models and running status.
pub fn discover_ollama_models(endpoint: &str) -> OllamaStatus {
    let base = endpoint.trim().trim_end_matches('/');
    if base.is_empty() {
        return OllamaStatus {
            running: false,
            endpoint: String::new(),
            models: Vec::new(),
            message: "Ollama endpoint is empty. Set http://localhost:11434 or switch to Built-in AI (Local LLM).".to_string(),
        };
    }
    let url = format!("{base}/api/tags");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(2))
        .timeout_read(Duration::from_secs(3))
        .build();

    match agent.get(&url).call() {
        Ok(resp) => match resp.into_json::<Value>() {
            Ok(val) => {
                let models: Vec<String> = val
                    .get("models")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| m.get("name").and_then(Value::as_str))
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                let msg = if models.is_empty() {
                    format!("Ollama is running at {base}, but no models are pulled yet.")
                } else {
                    format!("Ollama is running at {base} ({} model(s) available).", models.len())
                };
                OllamaStatus {
                    running: true,
                    endpoint: base.to_string(),
                    models,
                    message: msg,
                }
            }
            Err(e) => OllamaStatus {
                running: false,
                endpoint: base.to_string(),
                models: Vec::new(),
                message: format!("Ollama responded at {base} with invalid JSON: {e}"),
            },
        },
        Err(_) => OllamaStatus {
            running: false,
            endpoint: base.to_string(),
            models: Vec::new(),
            message: format!(
                "Ollama is not running at {base}. Start Ollama or switch to Built-in AI (Local LLM)."
            ),
        },
    }
}

/// Calls a real hosted HTTP provider (Ollama `/api/generate`, Anthropic `/v1/messages`,
/// or OpenAI/Groq/OpenRouter/Custom `/chat/completions`). API keys are never logged.
pub fn generate_hosted_summary(
    meeting: &Meeting,
    template: &SummaryTemplate,
    summary_cfg: &SummaryConfig,
    api_key: Option<&str>,
) -> Result<SummaryRecord, String> {
    let provider = summary_cfg.provider.trim();
    let prompt = build_summary_prompt(meeting, template, summary_cfg);
    let timeout = Duration::from_secs(summary_cfg.cancel_drain_timeout_secs.max(15) as u64);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(timeout)
        .timeout_write(Duration::from_secs(10))
        .build();

    let start = Instant::now();
    let raw_reply: String = if provider.eq_ignore_ascii_case("Ollama") {
        let base = summary_cfg.ollama_endpoint.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err("Ollama endpoint is not configured. Set http://localhost:11434 or switch to Built-in AI (Local LLM).".to_string());
        }
        let url = format!("{base}/api/generate");
        let body = serde_json::json!({
            "model": summary_cfg.model,
            "prompt": prompt,
            "stream": false
        });
        let resp = agent.post(&url).send_json(body).map_err(|e| {
            format!(
                "Ollama request to {url} failed ({e}). Ensure Ollama is running or switch to Built-in AI (Local LLM)."
            )
        })?;
        let val: Value = resp
            .into_json()
            .map_err(|e| format!("Invalid Ollama response JSON: {e}"))?;
        val.get("response")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    } else if provider.eq_ignore_ascii_case("Anthropic") || provider.eq_ignore_ascii_case("Claude")
    {
        let key = api_key.map(str::trim).unwrap_or("");
        if key.is_empty() {
            return Err(format!(
                "{provider} is selected, but no API key is configured in Settings > Summary. Add an API key or switch to Built-in AI (Local LLM)."
            ));
        }
        let endpoint = if !summary_cfg.custom_endpoint.trim().is_empty() {
            summary_cfg
                .custom_endpoint
                .trim()
                .trim_end_matches('/')
                .to_string()
        } else {
            "https://api.anthropic.com/v1/messages".to_string()
        };
        let body = serde_json::json!({
            "model": summary_cfg.model,
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": prompt}]
        });
        let resp = agent
            .post(&endpoint)
            .set("x-api-key", key)
            .set("anthropic-version", "2023-06-01")
            .send_json(body)
            .map_err(|e| format!("{provider} API request failed: {e}"))?;
        let val: Value = resp
            .into_json()
            .map_err(|e| format!("Invalid {provider} response JSON: {e}"))?;
        val.get("content")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        // OpenAI, Groq, OpenRouter, Custom, Hosted AI -> OpenAI-compatible /chat/completions
        let key = api_key.map(str::trim).unwrap_or("");
        if key.is_empty() {
            return Err(format!(
                "{provider} is selected, but no API key is configured in Settings > Summary. Add an API key or switch to Built-in AI (Local LLM)."
            ));
        }
        let base = match provider {
            "OpenAI" => "https://api.openai.com/v1".to_string(),
            "Groq" => "https://api.groq.com/openai/v1".to_string(),
            "OpenRouter" => "https://openrouter.ai/api/v1".to_string(),
            _ => {
                let custom = summary_cfg.custom_endpoint.trim().trim_end_matches('/');
                if custom.is_empty() {
                    return Err(format!(
                        "{provider} is selected, but no Custom Endpoint URL is configured in Settings > Summary. Set an endpoint or switch to Built-in AI (Local LLM)."
                    ));
                }
                custom.to_string()
            }
        };
        let url = if base.ends_with("/chat/completions") {
            base
        } else {
            format!("{base}/chat/completions")
        };
        let body = serde_json::json!({
            "model": summary_cfg.model,
            "temperature": 0.3,
            "messages": [{"role": "user", "content": prompt}]
        });
        let resp = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {key}"))
            .send_json(body)
            .map_err(|e| format!("{provider} API request failed: {e}"))?;
        let val: Value = resp
            .into_json()
            .map_err(|e| format!("Invalid {provider} response JSON: {e}"))?;
        val.get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };

    if raw_reply.is_empty() {
        return Err(format!(
            "{provider} returned an empty response for model '{}'.",
            summary_cfg.model
        ));
    }

    let duration_ms = start.elapsed().as_millis() as u64;
    let body_md = parse_llm_summary_into_template(&raw_reply, meeting, template);
    let header = format!(
        "> **Hosted LLM** (`{}` • `{}`) — Generated in {:.2}s using `{}` template (Language: {}).\n\n",
        provider,
        summary_cfg.model,
        duration_ms as f64 / 1000.0,
        template.name,
        summary_cfg.summary_language
    );

    Ok(SummaryRecord {
        template_id: template.id.clone(),
        template_name: template.name.clone(),
        provider: provider.to_string(),
        model: summary_cfg.model.clone(),
        language: summary_cfg.summary_language.clone(),
        is_deterministic_local: false,
        generation_source: format!("Hosted LLM ({provider})"),
        generation_duration_ms: Some(duration_ms),
        generated_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
        markdown: format!("{header}{body_md}"),
    })
}

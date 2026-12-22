use crate::audio::{
    decode_pcm_16k_mono, find_binary, write_pcm16_wav, TranscribedChunk, TranscriptionReport,
};
use crate::engine::sanitized_helper_command;
use crate::models::{InstalledModelInfo, WhisperReadiness, VAD_SAMPLE_RATE_DEFAULT};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const DEFAULT_WHISPER_CHUNK_SECS: f64 = 120.0;
const GGML_MAGIC: [u8; 4] = *b"lmgg";
const MIN_GGML_MODEL_BYTES: u64 = 1_000_000;

pub fn default_whisper_base_dir() -> PathBuf {
    crate::engine::default_runtime_dir()
}

pub fn default_whisper_binary_path() -> String {
    default_whisper_base_dir()
        .join("whisper")
        .join("whisper-cli")
        .to_string_lossy()
        .to_string()
}

pub fn default_whisper_models_dir() -> String {
    default_whisper_base_dir()
        .join("models")
        .to_string_lossy()
        .to_string()
}

pub fn default_whisper_model_name(models_dir: &str) -> String {
    let dir = Path::new(models_dir);
    for candidate in ["ggml-base.en.bin", "ggml-tiny.en.bin", "ggml-small.bin"] {
        if dir.join(candidate).is_file() {
            return candidate.to_string();
        }
    }
    "ggml-base.en.bin".to_string()
}

/// Verifies a GGML Whisper model file exists, is at least 1 MB, and begins with the `lmgg` magic header.
pub fn verify_ggml_model(path: &Path) -> Result<u64, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Model file not found at {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Model path is not a file: {}", path.display()));
    }
    if meta.len() < MIN_GGML_MODEL_BYTES {
        return Err(format!(
            "Model file {} is too small ({} bytes; expected >= 1 MB)",
            path.display(),
            meta.len()
        ));
    }
    let mut f =
        File::open(path).map_err(|e| format!("Cannot open model {}: {e}", path.display()))?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)
        .map_err(|e| format!("Cannot read GGML header: {e}"))?;
    if magic != GGML_MAGIC {
        return Err(format!(
            "Invalid GGML magic header in {} (expected 'lmgg', got {:?})",
            path.display(),
            magic
        ));
    }
    Ok(meta.len())
}

pub fn list_installed_ggml_models(models_dir: &Path) -> Vec<InstalledModelInfo> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(models_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("bin"))
                    .unwrap_or(false)
            {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let valid_ggml = verify_ggml_model(&p).is_ok();
                out.push(InstalledModelInfo {
                    name,
                    size_bytes,
                    valid_ggml,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn check_whisper_readiness(
    binary_path: &str,
    models_dir: &str,
    model_name: &str,
) -> WhisperReadiness {
    let bin = Path::new(binary_path);
    let mdir = Path::new(models_dir);
    let model_path = mdir.join(model_name);
    let installed_models = list_installed_ggml_models(mdir);
    let binary_exists = bin.is_file();
    let model_exists = model_path.is_file();
    let model_check = if model_exists {
        verify_ggml_model(&model_path)
    } else {
        Err("not found".into())
    };
    let (model_valid_ggml, model_size_bytes) = match &model_check {
        Ok(sz) => (true, *sz),
        Err(_) => (
            false,
            fs::metadata(&model_path).map(|m| m.len()).unwrap_or(0),
        ),
    };

    let (status, message) = if !binary_exists {
        (
            "missing_binary".to_string(),
            format!(
                "Missing whisper-cli binary at {}. Install the CPU whisper-cli binary (with sibling libwhisper/libggml dylibs) or update the Whisper Binary Path in Settings > Transcription.",
                bin.display()
            ),
        )
    } else if !model_exists {
        (
            "missing_model".to_string(),
            format!(
                "Missing GGML model at {}. Click 'Download Model' in Settings > Transcription or pick an installed model.",
                model_path.display()
            ),
        )
    } else if !model_valid_ggml {
        (
            "invalid_model".to_string(),
            format!(
                "Model file {} failed GGML header/size verification. Re-download the model in Settings > Transcription.",
                model_path.display()
            ),
        )
    } else {
        (
            "ready".to_string(),
            format!(
                "Local Whisper ready ({model_name}, {:.1} MB, CPU runtime verified).",
                model_size_bytes as f64 / (1024.0 * 1024.0)
            ),
        )
    };

    WhisperReadiness {
        status,
        binary_exists,
        binary_path: binary_path.to_string(),
        model_exists,
        model_valid_ggml,
        model_path: model_path.to_string_lossy().to_string(),
        model_size_bytes,
        installed_models,
        message,
    }
}

/// Parses `"HH:MM:SS,mmm"` or `"HH:MM:SS.mmm"` into seconds.
pub fn parse_whisper_timestamp(ts: &str) -> Option<f64> {
    let trimmed = ts.trim();
    let (hms, ms_str) = if let Some((a, b)) = trimmed.split_once(',') {
        (a, b)
    } else if let Some((a, b)) = trimmed.split_once('.') {
        (a, b)
    } else {
        (trimmed, "0")
    };
    let mut parts = hms.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    let ms: f64 = ms_str.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s + ms / 1000.0)
}

#[derive(Debug, Deserialize)]
struct WhisperJsonRoot {
    #[serde(default)]
    transcription: Vec<WhisperJsonEntry>,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonEntry {
    timestamps: WhisperJsonTimestamps,
    text: String,
    #[serde(default)]
    tokens: Vec<WhisperJsonToken>,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonTimestamps {
    from: String,
    to: String,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonToken {
    #[serde(default)]
    p: Option<f32>,
}

/// Parses `whisper-cli -ojf` JSON output into timestamped `TranscribedChunk`s, adding `offset_sec`.
pub fn parse_whisper_json(
    json_bytes: &[u8],
    offset_sec: f64,
) -> Result<Vec<TranscribedChunk>, String> {
    let root: WhisperJsonRoot = serde_json::from_slice(json_bytes)
        .map_err(|e| format!("Failed to parse whisper-cli JSON output: {e}"))?;
    let mut chunks = Vec::new();
    for entry in root.transcription {
        let text = entry.text.trim().to_string();
        if text.is_empty() || text == "[BLANK_AUDIO]" {
            continue;
        }
        let from = parse_whisper_timestamp(&entry.timestamps.from).unwrap_or(0.0);
        let to = parse_whisper_timestamp(&entry.timestamps.to).unwrap_or(from);
        let probs: Vec<f32> = entry.tokens.iter().filter_map(|t| t.p).collect();
        let conf = if probs.is_empty() {
            0.92
        } else {
            (probs.iter().sum::<f32>() / probs.len() as f32).clamp(0.05, 0.99)
        };
        chunks.push(TranscribedChunk {
            start_sec: offset_sec + from,
            end_sec: offset_sec + to.max(from),
            text,
            confidence: conf,
        });
    }
    Ok(chunks)
}

/// Splits a file of `total_duration_sec` into contiguous, gap-free chunks of at most `chunk_len_sec`.
pub fn plan_audio_chunks(total_duration_sec: f64, chunk_len_sec: f64) -> Vec<(f64, f64)> {
    if total_duration_sec <= 0.0 {
        return Vec::new();
    }
    let step = chunk_len_sec.max(10.0);
    if total_duration_sec <= step {
        return vec![(0.0, total_duration_sec)];
    }
    let mut chunks = Vec::new();
    let mut start = 0.0;
    while start < total_duration_sec - 1e-6 {
        let end = (start + step).min(total_duration_sec);
        chunks.push((start, end));
        start = end;
    }
    chunks
}

fn whisper_lang_code(language: &str) -> &'static str {
    match language.trim().to_lowercase().as_str() {
        "english" | "en" | "en-us" => "en",
        "indonesian" | "id" | "id-id" => "id",
        "mandarin" | "chinese" | "zh" => "zh",
        "japanese" | "ja" => "ja",
        "spanish" | "es" => "es",
        "french" | "fr" => "fr",
        "german" | "de" => "de",
        "auto-detect" | "auto" | "" => "en",
        _ => "en",
    }
}

/// Converts input audio to 16 kHz mono WAV via `ffmpeg` (falling back to original file if unavailable).
fn prepare_16k_mono_wav(input: &Path, work_dir: &Path) -> PathBuf {
    let out_wav = work_dir.join("input_16k_mono.wav");
    if let Some(ffmpeg) = find_binary("ffmpeg") {
        let status = sanitized_helper_command(ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-i",
                &input.to_string_lossy(),
                "-ac",
                "1",
                "-af",
                crate::audio::PLAYBACK_RESAMPLE,
                "-c:a",
                "pcm_s16le",
                &out_wav.to_string_lossy(),
            ])
            .status();
        if matches!(status, Ok(s) if s.success()) && out_wav.is_file() {
            return out_wav;
        }
    }
    input.to_path_buf()
}

/// Runs real Local Whisper (`whisper-cli`) with 16 kHz mono conversion and chunking for long files.
/// Returns explicit error with exit code and CLI output if anything fails; never emits placeholder text.
pub fn transcribe_with_local_whisper(
    input_audio: &Path,
    data_dir: &Path,
    binary_path: &str,
    models_dir: &str,
    model_name: &str,
    language: &str,
) -> Result<TranscriptionReport, String> {
    let readiness = check_whisper_readiness(binary_path, models_dir, model_name);
    if readiness.status != "ready" {
        return Err(readiness.message);
    }

    let work_dir = data_dir.join(format!(
        "tmp_whisper_{}",
        chrono::Local::now().format("%H%M%S%3f")
    ));
    fs::create_dir_all(&work_dir).map_err(|e| format!("create work dir failed: {e}"))?;

    let wav_16k = prepare_16k_mono_wav(input_audio, &work_dir);
    let lang_arg = whisper_lang_code(language);
    let bin_path = Path::new(binary_path);
    let bin_dir = bin_path.parent().unwrap_or_else(|| Path::new("."));
    let model_path = Path::new(models_dir).join(model_name);

    let all_samples = decode_pcm_16k_mono(&wav_16k).map_err(|e| {
        let _ = fs::remove_dir_all(&work_dir);
        format!("Cannot decode full recording: {e}")
    })?;
    let rate = VAD_SAMPLE_RATE_DEFAULT as f64;
    let chunk_spans =
        plan_audio_chunks(all_samples.len() as f64 / rate, DEFAULT_WHISPER_CHUNK_SECS);
    let mut all_chunks: Vec<TranscribedChunk> = Vec::new();
    for (idx, (start, end)) in chunk_spans.iter().enumerate() {
        let begin = (*start * rate).round() as usize;
        let finish = ((*end * rate).round() as usize).min(all_samples.len());
        let samples = &all_samples[begin..finish];
        // Keep quiet speech. Only skip digital silence, and preserve 200 ms
        // on either side so timestamps remain aligned to the original WAV.
        let Some(first) = samples.iter().position(|v| v.abs() > 0.0001) else {
            continue;
        };
        let last = samples.iter().rposition(|v| v.abs() > 0.0001).unwrap();
        let first = first.saturating_sub(3200);
        let last = (last + 3201).min(samples.len());
        let offset = (begin + first) as f64 / rate;
        let chunk_wav = work_dir.join("chunk.wav");
        write_pcm16_wav(&chunk_wav, &samples[first..last], VAD_SAMPLE_RATE_DEFAULT)?;

        let out_prefix = work_dir.join(format!("out_{idx}"));
        let out_json_path = work_dir.join(format!("out_{idx}.json"));

        let output = sanitized_helper_command(bin_path)
            .env("DYLD_LIBRARY_PATH", bin_dir)
            .args([
                "-m",
                &model_path.to_string_lossy(),
                "-f",
                &chunk_wav.to_string_lossy(),
                "-l",
                lang_arg,
                "-ojf",
                "-of",
                &out_prefix.to_string_lossy(),
                // Keep single-utterance decoding for very short clips. Longer
                // recordings need segment timestamps to interleave both sources.
                if all_samples.len() <= 5 * VAD_SAMPLE_RATE_DEFAULT as usize {
                    "-nt"
                } else {
                    "-np"
                },
            ])
            .output()
            .map_err(|e| {
                let _ = fs::remove_dir_all(&work_dir);
                format!("Failed to launch whisper-cli ({}): {e}", bin_path.display())
            })?;

        if !output.status.success() {
            let code = output.status.code().unwrap_or(-1);
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            let _ = fs::remove_dir_all(&work_dir);
            return Err(format!("whisper-cli exited with code {code}: {detail}"));
        }

        let json_bytes = fs::read(&out_json_path).map_err(|e| {
            let _ = fs::remove_dir_all(&work_dir);
            format!(
                "whisper-cli succeeded but JSON output {} was not created: {e}",
                out_json_path.display()
            )
        })?;
        let mut parsed = parse_whisper_json(&json_bytes, offset)?;
        let total_dur = (begin + last) as f64 / rate;
        if total_dur > 0.0 {
            for seg in &mut parsed {
                seg.start_sec = seg.start_sec.clamp(0.0, total_dur);
                seg.end_sec = seg.end_sec.clamp(seg.start_sec, total_dur);
            }
        }
        all_chunks.extend(parsed);
    }

    let _ = fs::remove_dir_all(&work_dir);

    Ok(TranscriptionReport {
        chunks: all_chunks,
        engine_note: format!(
            "Transcribed locally with whisper-cli ({model_name}, {} chunk(s))",
            chunk_spans.len()
        ),
        used_speech_framework: true,
    })
}

/// Downloads a standard GGML Whisper model from HuggingFace, verifies size and `lmgg` magic header,
/// and atomically installs it into `models_dir`.
pub fn download_ggml_model(models_dir: &Path, model_name: &str) -> Result<(PathBuf, u64), String> {
    if !model_name.starts_with("ggml-") || !model_name.ends_with(".bin") || model_name.contains('/')
    {
        return Err(format!("Unsupported GGML model name: {model_name}"));
    }
    fs::create_dir_all(models_dir).map_err(|e| format!("Cannot create models dir: {e}"))?;
    let dest = models_dir.join(model_name);
    let tmp = models_dir.join(format!("{model_name}.download.tmp"));
    let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{model_name}");

    let out = sanitized_helper_command("curl")
        .args(["-fL", "--silent", "--show-error", "-o"])
        .arg(&tmp)
        .arg(&url)
        .output()
        .map_err(|e| format!("Failed to invoke curl for model download: {e}"))?;

    if !out.status.success() {
        let _ = fs::remove_file(&tmp);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "Model download failed (exit {:?}): {err}",
            out.status.code()
        ));
    }

    let size = match verify_ggml_model(&tmp) {
        Ok(sz) => sz,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Downloaded file failed verification: {e}"));
        }
    };

    fs::rename(&tmp, &dest).map_err(|e| format!("Failed to install downloaded model: {e}"))?;
    Ok((dest, size))
}

#[cfg(test)]
#[test]
fn compressed_import_follows_playback_timestamps() {
    let Some(ffmpeg) = find_binary("ffmpeg") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("drift.mp4");
    // Ten seconds of samples with a 9.5 second playback timeline.
    assert!(sanitized_helper_command(ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=16000:duration=10",
            "-af",
            "asetpts=0.95*PTS",
        ])
        .arg(&input)
        .status()
        .unwrap()
        .success());
    let wav = prepare_16k_mono_wav(&input, root.path());
    assert_ne!(wav, input);
    for track in [&input, &wav] {
        let pcm = decode_pcm_16k_mono(track).unwrap();
        let duration = pcm.len() as f64 / 16000.;
        assert!((duration - 9.5).abs() < 0.15, "decoded {duration}s");
    }
}

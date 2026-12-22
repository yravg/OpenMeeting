use crate::audio::find_binary;
use crate::engine::{format_concise_helper_error, format_duration, sanitized_helper_command};
use crate::models::{DiarizationReadiness, ProConfig, SpeakerProfile, TranscriptSegment};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_DIARIZATION_THRESHOLD: f32 = 0.75;
pub const MIN_ONNX_MODEL_SIZE_BYTES: u64 = 1_048_576; // 1 MiB minimum
pub const WESPEAKER_ONNX_DOWNLOAD_URL: &str =
    "https://huggingface.co/onnx-community/wespeaker-voxceleb-resnet34-LM/resolve/main/onnx/model.onnx";

pub fn default_diarization_python_path() -> String {
    crate::engine::default_runtime_dir()
        .join("venv")
        .join("bin")
        .join("python")
        .to_string_lossy()
        .to_string()
}

pub fn default_diarization_model_path() -> String {
    crate::engine::default_runtime_dir()
        .join("models")
        .join("diarization")
        .join("wespeaker_resnet34.onnx")
        .to_string_lossy()
        .to_string()
}

pub fn default_diarization_threshold() -> f32 {
    DEFAULT_DIARIZATION_THRESHOLD
}

/// Locates `diarize.py` inside the packaged macOS app bundle (`Contents/Resources/diarize.py`)
/// or relative to the executable / working directory during development and tests.
pub fn resolve_diarize_script_path() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            for rel in [
                "../Resources/diarize.py",
                "../../scripts/diarize.py",
                "../../../scripts/diarize.py",
            ] {
                let candidate = exe_dir.join(rel);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    let cwd_script = PathBuf::from("scripts/diarize.py");
    if cwd_script.is_file() {
        return Ok(cwd_script);
    }
    Err("diarize.py helper script not found in bundle Resources or scripts/".to_string())
}

pub fn check_diarization_readiness(
    python_path: &str,
    model_path: &str,
    threshold: f32,
) -> DiarizationReadiness {
    let py = PathBuf::from(python_path.trim());
    let model = PathBuf::from(model_path.trim());
    let python_exists = py.is_file();
    let model_meta = fs::metadata(&model).ok();
    let model_exists = model_meta.as_ref().map(|m| m.is_file()).unwrap_or(false);
    let model_size_bytes = model_meta.map(|m| m.len()).unwrap_or(0);

    if !python_exists {
        return DiarizationReadiness {
            status: "missing_python".to_string(),
            python_exists: false,
            onnxruntime_available: false,
            model_exists,
            model_size_bytes,
            python_path: py.to_string_lossy().to_string(),
            model_path: model.to_string_lossy().to_string(),
            threshold,
            message: format!(
                "Missing Python interpreter at '{}'. Point to a Python 3.11 venv with onnxruntime and numpy installed in Settings > Transcription.",
                py.display()
            ),
        };
    }

    let ort_check = sanitized_helper_command(&py)
        .args(["-c", "import onnxruntime, numpy"])
        .output();
    let onnxruntime_available = ort_check
        .as_ref()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !onnxruntime_available {
        let err_detail = ort_check
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
            .unwrap_or_else(|| "cannot execute python".into());
        let concise = format_concise_helper_error(
            &format!("ONNX Runtime or NumPy unavailable in '{}'", py.display()),
            &err_detail,
            None,
        );
        return DiarizationReadiness {
            status: "missing_onnxruntime".to_string(),
            python_exists: true,
            onnxruntime_available: false,
            model_exists,
            model_size_bytes,
            python_path: py.to_string_lossy().to_string(),
            model_path: model.to_string_lossy().to_string(),
            threshold,
            message: concise,
        };
    }

    if !model_exists {
        return DiarizationReadiness {
            status: "missing_model".to_string(),
            python_exists: true,
            onnxruntime_available: true,
            model_exists: false,
            model_size_bytes: 0,
            python_path: py.to_string_lossy().to_string(),
            model_path: model.to_string_lossy().to_string(),
            threshold,
            message: format!(
                "Missing diarization ONNX model at '{}'. Click Download Diarization Model in Settings > Transcription.",
                model.display()
            ),
        };
    }

    if model_size_bytes < MIN_ONNX_MODEL_SIZE_BYTES {
        return DiarizationReadiness {
            status: "invalid_model".to_string(),
            python_exists: true,
            onnxruntime_available: true,
            model_exists: true,
            model_size_bytes,
            python_path: py.to_string_lossy().to_string(),
            model_path: model.to_string_lossy().to_string(),
            threshold,
            message: format!(
                "Diarization model at '{}' is too small ({model_size_bytes} bytes). Re-download WeSpeaker ResNet34 ONNX.",
                model.display()
            ),
        };
    }

    DiarizationReadiness {
        status: "ready".to_string(),
        python_exists: true,
        onnxruntime_available: true,
        model_exists: true,
        model_size_bytes,
        python_path: py.to_string_lossy().to_string(),
        model_path: model.to_string_lossy().to_string(),
        threshold,
        message: format!(
            "WeSpeaker ResNet34 ONNX ready ({:.1} MB, threshold {:.2}) via {}",
            model_size_bytes as f64 / (1024.0 * 1024.0),
            threshold,
            py.display()
        ),
    }
}

pub fn download_diarization_model(model_path: &Path) -> Result<(PathBuf, u64), String> {
    if let Some(parent) = model_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create diarization model directory: {e}"))?;
    }
    let part = model_path.with_extension("onnx.part");
    let _ = fs::remove_file(&part);

    let out = sanitized_helper_command("curl")
        .args(["-fL", "--retry", "2", "-o"])
        .arg(&part)
        .arg(WESPEAKER_ONNX_DOWNLOAD_URL)
        .output()
        .map_err(|e| format!("Failed to invoke curl for diarization model download: {e}"))?;

    if !out.status.success() {
        let _ = fs::remove_file(&part);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "Diarization model download failed (exit {:?}): {stderr}",
            out.status.code()
        ));
    }

    let size = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if size < MIN_ONNX_MODEL_SIZE_BYTES {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "Downloaded diarization model failed size verification ({size} bytes)"
        ));
    }

    fs::rename(&part, model_path)
        .map_err(|e| format!("Failed to finalize downloaded diarization model: {e}"))?;
    Ok((model_path.to_path_buf(), size))
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom < 1e-12 {
        0.0
    } else {
        dot / denom
    }
}

fn l2_normalize(vec: &[f32]) -> Vec<f32> {
    let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm < 1e-12 {
        vec.to_vec()
    } else {
        vec.iter().map(|x| x / norm).collect()
    }
}

#[derive(Debug, Clone, Serialize)]
struct HelperSegmentInput {
    start: f64,
    end: f64,
    text: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HelperSegmentOutput {
    pub index: usize,
    pub cluster_id: usize,
    pub speaker_label: String,
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone, Deserialize)]
struct HelperResponse {
    pub ok: bool,
    pub speaker_count: Option<usize>,
    pub segments: Option<Vec<HelperSegmentOutput>>,
    pub error: Option<String>,
}

/// Converts any audio file to 16 kHz mono 16-bit PCM WAV using `ffmpeg` (matching Whisper).
fn convert_to_16k_mono_wav(input: &Path, output: &Path) -> Result<(), String> {
    let ffmpeg = find_binary("ffmpeg").ok_or_else(|| {
        "ffmpeg not found; required to convert audio to 16 kHz mono WAV".to_string()
    })?;
    let out = sanitized_helper_command(ffmpeg)
        .args(["-y", "-i"])
        .arg(input)
        .args(["-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(output)
        .output()
        .map_err(|e| format!("Failed to invoke ffmpeg: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "ffmpeg 16 kHz mono conversion failed (exit {:?}): {stderr}",
            out.status.code()
        ));
    }
    Ok(())
}

/// Detects active speech utterances (50 ms window, RMS > 0.015, min 200 ms) inside a 16 kHz mono WAV
/// range `[start_sec, end_sec]`. Used when Whisper merges multiple short alternating speaker turns
/// into a single long segment (> 3.5 s).
fn split_long_segment_by_energy(
    wav_16k_path: &Path,
    seg: &TranscriptSegment,
) -> Option<Vec<TranscriptSegment>> {
    if (seg.audio_end_time - seg.audio_start_time) <= 3.5 {
        return None;
    }
    let mut reader = hound::WavReader::open(wav_16k_path).ok()?;
    let sr = reader.spec().sample_rate as usize;
    if sr == 0 {
        return None;
    }
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .filter_map(Result::ok)
        .map(|s| s as f32 / 32768.0)
        .collect();

    let s0 = ((seg.audio_start_time.max(0.0)) * sr as f64) as usize;
    let s1 = ((seg.audio_end_time.max(seg.audio_start_time)) * sr as f64).min(samples.len() as f64)
        as usize;
    if s1 <= s0 + sr {
        return None;
    }
    let slice = &samples[s0..s1];
    let win = (sr / 20).max(1); // 50 ms
    let mut intervals: Vec<(f64, f64)> = Vec::new();
    let mut in_seg = false;
    let mut cur_start = 0.0f64;

    for (idx, chunk) in slice.chunks(win).enumerate() {
        let rms = (chunk.iter().map(|x| x * x).sum::<f32>() / chunk.len().max(1) as f32).sqrt();
        let t = seg.audio_start_time + (idx as f64 * 0.05);
        if rms > 0.015 && !in_seg {
            in_seg = true;
            cur_start = t;
        } else if rms <= 0.015 && in_seg {
            if t - cur_start >= 0.25 {
                intervals.push((cur_start, t));
            }
            in_seg = false;
        }
    }
    if in_seg {
        let end_t = seg.audio_end_time;
        if end_t - cur_start >= 0.25 {
            intervals.push((cur_start, end_t));
        }
    }
    if intervals.len() < 2 {
        return None;
    }

    // Distribute the segment's words proportionally across the detected speech utterances
    let words: Vec<&str> = seg.text.split_whitespace().collect();
    let total_intervals = intervals.len();
    let mut out = Vec::with_capacity(total_intervals);
    for (i, (st, en)) in intervals.into_iter().enumerate() {
        let text = if words.len() >= total_intervals {
            let w0 = i * words.len() / total_intervals;
            let w1 = (i + 1) * words.len() / total_intervals;
            words[w0..w1].join(" ")
        } else {
            seg.text.clone()
        };
        out.push(TranscriptSegment {
            id: 0,
            timestamp: format_duration(st),
            audio_start_time: st,
            audio_end_time: en,
            speaker_key: seg.speaker_key.clone(),
            speaker_name: seg.speaker_name.clone(),
            text,
            confidence: seg.confidence,
            hand_edited_speaker: seg.hand_edited_speaker,
        });
    }
    Some(out)
}

/// Applies diarization cluster outputs to `segments` and matches/persists 256-dim embeddings
/// against `profiles` using `threshold`. Preserves `hand_edited_speaker` labels.
pub fn apply_diarization_with_profiles(
    segments: &mut [TranscriptSegment],
    helper_outputs: &[HelperSegmentOutput],
    profiles: &mut Vec<SpeakerProfile>,
    threshold: f32,
    auto_match_profiles: bool,
) -> usize {
    // Group embeddings by cluster_id
    let mut cluster_embs: std::collections::BTreeMap<usize, Vec<&[f32]>> =
        std::collections::BTreeMap::new();
    for out in helper_outputs {
        if out.embedding.len() == 256 {
            cluster_embs
                .entry(out.cluster_id)
                .or_default()
                .push(out.embedding.as_slice());
        }
    }

    // Compute normalized centroid per cluster and match against persisted profiles
    let mut cluster_to_speaker: std::collections::HashMap<usize, (String, String)> =
        std::collections::HashMap::new();
    let now_str = Local::now().format("%Y-%m-%d").to_string();

    for (cid, embs) in &cluster_embs {
        let mut mean = vec![0.0f32; 256];
        for e in embs {
            for (m, v) in mean.iter_mut().zip(e.iter()) {
                *m += *v;
            }
        }
        let denom = embs.len().max(1) as f32;
        for m in &mut mean {
            *m /= denom;
        }
        let centroid = l2_normalize(&mean);

        let mut matched_idx: Option<usize> = None;
        if auto_match_profiles {
            let mut best_sim = threshold;
            for (idx, prof) in profiles.iter().enumerate() {
                if prof.embedding.len() == 256 {
                    let sim = cosine_similarity(&centroid, &prof.embedding);
                    if sim >= best_sim {
                        best_sim = sim;
                        matched_idx = Some(idx);
                    }
                }
            }
        }

        if let Some(idx) = matched_idx {
            let prof = &mut profiles[idx];
            prof.sample_count += embs.len() as u32;
            prof.last_seen = now_str.clone();
            cluster_to_speaker.insert(*cid, (prof.speaker_key.clone(), prof.display_name.clone()));
        } else {
            let label = format!("Speaker {}", cid + 1);
            let key = format!("speaker_{}", cid + 1);
            if let Some(existing) = profiles
                .iter_mut()
                .find(|p| p.speaker_key == key && p.embedding.is_empty())
            {
                existing.embedding = centroid;
                existing.sample_count += embs.len() as u32;
                existing.last_seen = now_str.clone();
                cluster_to_speaker.insert(
                    *cid,
                    (existing.speaker_key.clone(), existing.display_name.clone()),
                );
            } else {
                let next_num = profiles.len() + 1;
                let new_key = format!("speaker_profile_{next_num}");
                let new_prof = SpeakerProfile {
                    id: format!("sp-{}", Local::now().format("%Y%m%d%H%M%S%3f")),
                    speaker_key: new_key.clone(),
                    display_name: label.clone(),
                    role: "Detected Speaker".to_string(),
                    color_idx: profiles.len() % 6,
                    sample_count: embs.len() as u32,
                    last_seen: now_str.clone(),
                    embedding: centroid,
                };
                profiles.push(new_prof);
                cluster_to_speaker.insert(*cid, (new_key, label));
            }
        }
    }

    for out in helper_outputs {
        if let Some(seg) = segments.get_mut(out.index) {
            if seg.hand_edited_speaker {
                continue;
            }
            if let Some((key, name)) = cluster_to_speaker.get(&out.cluster_id) {
                seg.speaker_key = key.clone();
                seg.speaker_name = name.clone();
            } else {
                seg.speaker_key = format!("speaker_{}", out.cluster_id + 1);
                seg.speaker_name = out.speaker_label.clone();
            }
        }
    }

    cluster_embs.len()
}

/// Runs the real local WeSpeaker ResNet34 ONNX diarizer on `audio_path` and `segments`,
/// updating `segments` with real speaker labels (`Speaker 1`, `Speaker 2`, or matched profile names)
/// and updating `profiles` with 256-dim embeddings.
pub fn diarize_meeting_segments(
    audio_path: &Path,
    segments: &mut Vec<TranscriptSegment>,
    profiles: &mut Vec<SpeakerProfile>,
    pro_cfg: &ProConfig,
    work_dir: &Path,
) -> Result<(usize, String), String> {
    diarize_with_count(audio_path, segments, profiles, pro_cfg, work_dir, 0)
}

pub fn diarize_with_count(
    audio_path: &Path,
    segments: &mut Vec<TranscriptSegment>,
    profiles: &mut Vec<SpeakerProfile>,
    pro_cfg: &ProConfig,
    work_dir: &Path,
    count: usize,
) -> Result<(usize, String), String> {
    if !pro_cfg.diarization_enabled {
        return Err("Speaker diarization is turned off in Settings.".to_string());
    }
    if segments.is_empty() {
        return Err("No transcript segments available to diarize.".to_string());
    }

    let readiness = check_diarization_readiness(
        &pro_cfg.diarization_python_path,
        &pro_cfg.diarization_model_path,
        pro_cfg.diarization_threshold,
    );
    if readiness.status != "ready" {
        return Err(readiness.message);
    }

    let script_path = resolve_diarize_script_path()?;
    fs::create_dir_all(work_dir).map_err(|e| format!("Cannot create diarization work dir: {e}"))?;
    let stamp = Local::now().format("%Y%m%d%H%M%S%3f").to_string();
    let wav_16k = work_dir.join(format!("diar_{stamp}_16k.wav"));
    let segs_json = work_dir.join(format!("diar_{stamp}_segs.json"));

    convert_to_16k_mono_wav(audio_path, &wav_16k)?;

    // Expand any single long Whisper segment (> 3.5s) containing multiple energy-separated utterances
    let mut expanded: Vec<TranscriptSegment> = Vec::new();
    for seg in segments.iter() {
        if let Some(parts) = split_long_segment_by_energy(&wav_16k, seg) {
            expanded.extend(parts);
        } else {
            expanded.push(seg.clone());
        }
    }
    for (idx, seg) in expanded.iter_mut().enumerate() {
        seg.id = (idx + 1) as u64;
    }

    let helper_in: Vec<HelperSegmentInput> = expanded
        .iter()
        .map(|s| HelperSegmentInput {
            start: s.audio_start_time,
            end: s.audio_end_time,
            text: s.text.clone(),
        })
        .collect();
    let json_bytes =
        serde_json::to_vec(&helper_in).map_err(|e| format!("Serialize segments failed: {e}"))?;
    fs::write(&segs_json, &json_bytes).map_err(|e| format!("Write segments JSON failed: {e}"))?;

    let out = sanitized_helper_command(&readiness.python_path)
        .arg(&script_path)
        .args(["--audio"])
        .arg(&wav_16k)
        .args(["--model", &readiness.model_path, "--segments"])
        .arg(&segs_json)
        .args(["--speakers", &count.to_string()])
        .args([
            "--threshold",
            &format!("{:.3}", pro_cfg.diarization_threshold),
        ])
        .output()
        .map_err(|e| format!("Failed to invoke diarization helper: {e}"))?;

    let _ = fs::remove_file(&wav_16k);
    let _ = fs::remove_file(&segs_json);

    let stdout_str = String::from_utf8_lossy(&out.stdout);
    let stderr_str = String::from_utf8_lossy(&out.stderr);

    let parsed: HelperResponse = serde_json::from_str(stdout_str.trim()).map_err(|_| {
        format_concise_helper_error(
            &format!("Diarization helper failed (exit {:?})", out.status.code()),
            if stderr_str.trim().is_empty() {
                stdout_str.trim()
            } else {
                stderr_str.trim()
            },
            Some(work_dir),
        )
    })?;

    if !parsed.ok {
        let raw_err = parsed
            .error
            .unwrap_or_else(|| format!("exit {:?}", out.status.code()));
        return Err(format_concise_helper_error(
            "Diarization helper error",
            &raw_err,
            Some(work_dir),
        ));
    }

    let helper_segs = parsed.segments.unwrap_or_default();
    let speaker_count = apply_diarization_with_profiles(
        &mut expanded,
        &helper_segs,
        profiles,
        pro_cfg.diarization_threshold,
        pro_cfg.auto_match_profiles,
    );
    *segments = expanded;
    let reported = parsed.speaker_count.unwrap_or(speaker_count);
    Ok((
        reported,
        format!(
            "WeSpeaker ResNet34 ONNX diarized {} segment(s) into {} speaker(s) (threshold {:.2})",
            segments.len(),
            reported,
            pro_cfg.diarization_threshold
        ),
    ))
}

use crate::engine::sanitized_helper_command;
use crate::models::{VAD_PRE_ROLL_MS_DEFAULT, VAD_REDEMPTION_MS_DEFAULT, VAD_SAMPLE_RATE_DEFAULT};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioMetadata {
    pub duration_seconds: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bit_depth: Option<u16>,
    pub codec: Option<String>,
    pub file_size_bytes: u64,
    pub modified_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechInterval {
    pub start_sec: f64,
    pub end_sec: f64,
    pub rms: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscribedChunk {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
    pub confidence: f32,
}

#[derive(Debug, Clone)]
pub struct TranscriptionReport {
    pub chunks: Vec<TranscribedChunk>,
    pub engine_note: String,
    pub used_speech_framework: bool,
}

pub fn find_binary(name: &str) -> Option<PathBuf> {
    for candidate in [
        PathBuf::from(format!("/opt/homebrew/bin/{name}")),
        PathBuf::from(format!("/usr/local/bin/{name}")),
        PathBuf::from(format!("/usr/bin/{name}")),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    Command::new("which")
        .arg(name)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .filter(|p| p.is_file())
}

/// Probes real container metadata via `ffprobe` (preferred), falling back to `afinfo` and `hound` WAV headers.
pub fn probe_audio_metadata(path: &Path) -> Result<AudioMetadata, String> {
    let fs_meta = fs::metadata(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if !fs_meta.is_file() {
        return Err(format!("Path is not a file: {}", path.display()));
    }
    let modified_at = fs_meta.modified().ok().map(|t| {
        let dt: chrono::DateTime<chrono::Local> = t.into();
        dt.format("%Y-%m-%d %H:%M").to_string()
    });
    let mut meta = AudioMetadata {
        file_size_bytes: fs_meta.len(),
        modified_at,
        ..Default::default()
    };

    // 1. Try ffprobe (ships with ffmpeg)
    if let Some(ffprobe) = find_binary("ffprobe") {
        if let Ok(out) = sanitized_helper_command(ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=codec_name,sample_rate,channels,bits_per_sample,duration:format=duration",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
        {
            if out.status.success() {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    if let Some(stream) = v
                        .get("streams")
                        .and_then(|s| s.as_array())
                        .and_then(|a| a.first())
                    {
                        meta.codec = stream
                            .get("codec_name")
                            .and_then(|x| x.as_str())
                            .map(String::from);
                        meta.sample_rate = stream
                            .get("sample_rate")
                            .and_then(|x| x.as_str())
                            .and_then(|s| s.parse::<u32>().ok());
                        meta.channels = stream
                            .get("channels")
                            .and_then(|x| x.as_u64())
                            .map(|c| c as u16);
                        meta.bit_depth = stream
                            .get("bits_per_sample")
                            .and_then(|x| x.as_u64())
                            .filter(|&b| b > 0)
                            .map(|b| b as u16);
                        if let Some(d) = stream
                            .get("duration")
                            .and_then(|x| x.as_str())
                            .and_then(|s| s.parse::<f64>().ok())
                        {
                            if d.is_finite() && d > 0.0 {
                                meta.duration_seconds = Some(d);
                            }
                        }
                    }
                    if meta.duration_seconds.is_none() {
                        if let Some(d) = v
                            .get("format")
                            .and_then(|f| f.get("duration"))
                            .and_then(|x| x.as_str())
                            .and_then(|s| s.parse::<f64>().ok())
                        {
                            if d.is_finite() && d > 0.0 {
                                meta.duration_seconds = Some(d);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Fallback: macOS afinfo
    if meta.duration_seconds.is_none() || meta.sample_rate.is_none() {
        if let Ok(out) = sanitized_helper_command("afinfo").arg(path).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let trimmed = line.trim();
                    if let Some(rest) = trimmed.strip_prefix("estimated duration:") {
                        if let Some(num) = rest.split_whitespace().next() {
                            if let Ok(d) = num.parse::<f64>() {
                                if d.is_finite() && d > 0.0 {
                                    meta.duration_seconds.get_or_insert(d);
                                }
                            }
                        }
                    } else if let Some(rest) = trimmed.strip_prefix("Data format:") {
                        // e.g. "1 ch,  16000 Hz, lpcm (0x0000000C) 16-bit little-endian signed integer"
                        for part in rest.split(',') {
                            let p = part.trim();
                            if let Some(ch) = p.strip_suffix(" ch") {
                                if let Ok(c) = ch.trim().parse::<u16>() {
                                    meta.channels.get_or_insert(c);
                                }
                            } else if let Some(hz) = p.strip_suffix(" Hz") {
                                if let Ok(sr) = hz.trim().parse::<u32>() {
                                    meta.sample_rate.get_or_insert(sr);
                                }
                            } else if meta.codec.is_none() {
                                if let Some(first_word) = p.split_whitespace().next() {
                                    meta.codec = Some(first_word.to_string());
                                }
                            }
                        }
                        if rest.contains("16-bit") {
                            meta.bit_depth.get_or_insert(16);
                        } else if rest.contains("24-bit") {
                            meta.bit_depth.get_or_insert(24);
                        } else if rest.contains("32-bit") {
                            meta.bit_depth.get_or_insert(32);
                        }
                    }
                }
            }
        }
    }

    // 3. Pure-Rust WAV header fallback via hound
    if meta.duration_seconds.is_none() {
        if let Ok(reader) = hound::WavReader::open(path) {
            let spec = reader.spec();
            meta.sample_rate.get_or_insert(spec.sample_rate);
            meta.channels.get_or_insert(spec.channels);
            meta.bit_depth.get_or_insert(spec.bits_per_sample);
            meta.codec.get_or_insert_with(|| "pcm_wav".into());
            let total_samples = reader.duration();
            if spec.sample_rate > 0 {
                meta.duration_seconds = Some(total_samples as f64 / spec.sample_rate as f64);
            }
        }
    }

    Ok(meta)
}

// Compressed meeting tracks can have overlapping packet timestamps. Keep
// the decoded sample clock aligned with playback across long recordings.
pub const PLAYBACK_RESAMPLE: &str = "aresample=16000:async=1000:first_pts=0";

/// Decodes an audio file into 16 kHz mono normalized `f32` samples using `ffmpeg` (or `hound` for WAV).
pub fn decode_pcm_16k_mono(path: &Path) -> Result<Vec<f32>, String> {
    if let Some(ffmpeg) = find_binary("ffmpeg") {
        let out = sanitized_helper_command(ffmpeg)
            .args([
                "-v",
                "error",
                "-i",
                &path.to_string_lossy(),
                "-ac",
                "1",
                "-af",
                crate::audio::PLAYBACK_RESAMPLE,
                "-f",
                "f32le",
                "pipe:1",
            ])
            .output()
            .map_err(|e| format!("ffmpeg decode failed: {e}"))?;
        if out.status.success() && !out.stdout.is_empty() {
            let mut samples = Vec::with_capacity(out.stdout.len() / 4);
            for &chunk in out.stdout.as_chunks::<4>().0 {
                samples.push(f32::from_le_bytes(chunk));
            }
            return Ok(samples);
        }
    }

    // Fallback: direct WAV read via hound + linear resample to 16 kHz mono
    let mut reader =
        hound::WavReader::open(path).map_err(|e| format!("Cannot decode audio: {e}"))?;
    let spec = reader.spec();
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            let max_val = (1i64 << (spec.bits_per_sample.saturating_sub(1))) as f32;
            reader
                .samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 / max_val)
                .collect()
        }
        hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
    };
    let ch = spec.channels.max(1) as usize;
    let mono: Vec<f32> = raw
        .chunks(ch)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect();
    Ok(resample_linear(
        &mono,
        spec.sample_rate,
        VAD_SAMPLE_RATE_DEFAULT,
    ))
}

pub fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if input.is_empty() || from_rate == 0 || to_rate == 0 || from_rate == to_rate {
        return input.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    let out_len = ((input.len() as f64) / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = input.get(idx).copied().unwrap_or(0.0);
        let s1 = input.get(idx + 1).copied().unwrap_or(s0);
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

/// Segments 16 kHz mono audio by real RMS speech energy using the evidenced
/// 300 ms pre-roll and 400 ms redemption hangover from `mechanics.json`.
pub fn segment_by_speech_energy(
    samples: &[f32],
    sample_rate: u32,
    pre_roll_ms: u32,
    redemption_ms: u32,
) -> Vec<SpeechInterval> {
    if samples.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let frame_ms = 30usize;
    let frame_len = ((sample_rate as usize) * frame_ms / 1000).max(1);
    let mut frame_rms: Vec<f32> = Vec::with_capacity(samples.len() / frame_len + 1);
    for chunk in samples.chunks(frame_len) {
        let sum_sq: f32 = chunk.iter().map(|&s| s * s).sum();
        frame_rms.push((sum_sq / chunk.len() as f32).sqrt());
    }
    if frame_rms.is_empty() {
        return Vec::new();
    }

    // Adaptive threshold based on noise floor + peak energy
    let mut sorted = frame_rms.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p20 = sorted[(sorted.len() * 20) / 100];
    let p90 = sorted[(sorted.len() * 90) / 100];
    let threshold = (p20 * 2.2).max(0.012).min((p90 * 0.45).max(0.012));

    let pre_frames = (pre_roll_ms as usize) / frame_ms;
    let redemption_frames = ((redemption_ms as usize) / frame_ms).max(1);
    let total_dur = samples.len() as f64 / sample_rate as f64;

    let mut intervals: Vec<SpeechInterval> = Vec::new();
    let mut in_speech = false;
    let mut seg_start = 0usize;
    let mut silence_run = 0usize;
    let mut peak_rms = 0.0f32;

    for (i, &rms) in frame_rms.iter().enumerate() {
        if rms >= threshold {
            if !in_speech {
                in_speech = true;
                seg_start = i.saturating_sub(pre_frames);
                peak_rms = rms;
            } else {
                peak_rms = peak_rms.max(rms);
            }
            silence_run = 0;
        } else if in_speech {
            silence_run += 1;
            if silence_run >= redemption_frames {
                let end_frame = i;
                let start_sec = (seg_start * frame_ms) as f64 / 1000.0;
                let end_sec = (((end_frame + 1) * frame_ms) as f64 / 1000.0).min(total_dur);
                if end_sec - start_sec >= 0.25 {
                    intervals.push(SpeechInterval {
                        start_sec,
                        end_sec,
                        rms: peak_rms,
                    });
                }
                in_speech = false;
                silence_run = 0;
                peak_rms = 0.0;
            }
        }
    }

    if in_speech {
        let start_sec = (seg_start * frame_ms) as f64 / 1000.0;
        let end_sec = total_dur;
        if end_sec - start_sec >= 0.20 {
            intervals.push(SpeechInterval {
                start_sec,
                end_sec,
                rms: peak_rms,
            });
        }
    }

    // Merge strictly overlapping intervals (from pre-roll)
    let mut merged: Vec<SpeechInterval> = Vec::new();
    for iv in intervals {
        if let Some(last) = merged.last_mut() {
            if iv.start_sec <= last.end_sec {
                last.end_sec = last.end_sec.max(iv.end_sec);
                last.rms = last.rms.max(iv.rms);
                continue;
            }
        }
        merged.push(iv);
    }
    merged
}

/// Locates or compiles the macOS Speech framework helper (`SFSpeechURLRecognitionRequest`).
#[cfg(target_os = "macos")]
fn ensure_speech_helper(data_dir: &Path) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("speech_transcribe");
            if bundled.is_file() {
                return Some(bundled);
            }
        }
    }
    let helper = data_dir.join("speech_transcribe");
    if helper.is_file() {
        return Some(helper);
    }
    let swift_src = data_dir.join("speech_transcribe.swift");
    let code = r#"import Foundation
import Speech

guard CommandLine.arguments.count >= 2 else {
    fputs("Usage: speech_transcribe <audio_path> [locale]\n", stderr)
    exit(2)
}
let fileUrl = URL(fileURLWithPath: CommandLine.arguments[1])
let localeId = CommandLine.arguments.count >= 3 ? CommandLine.arguments[2] : "en-US"
let sem = DispatchSemaphore(value: 0)
var authStatus: SFSpeechRecognizerAuthorizationStatus = SFSpeechRecognizer.authorizationStatus()
if authStatus == .notDetermined {
    SFSpeechRecognizer.requestAuthorization { st in
        authStatus = st
        sem.signal()
    }
    _ = sem.wait(timeout: .now() + 8)
}
guard authStatus == .authorized else {
    fputs("Speech recognition permission not granted (\(authStatus.rawValue)). Enable Speech Recognition in System Settings > Privacy & Security.\n", stderr)
    exit(10)
}
guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: localeId)), recognizer.isAvailable else {
    fputs("Speech recognizer unavailable for locale \(localeId).\n", stderr)
    exit(11)
}
let req = SFSpeechURLRecognitionRequest(url: fileUrl)
req.shouldReportPartialResults = false
if recognizer.supportsOnDeviceRecognition {
    req.requiresOnDeviceRecognition = true
}
var finalText = ""
var errMsg: String? = nil
let doneSem = DispatchSemaphore(value: 0)
recognizer.recognitionTask(with: req) { result, error in
    if let error = error {
        errMsg = error.localizedDescription
        doneSem.signal()
        return
    }
    if let result = result, result.isFinal {
        finalText = result.bestTranscription.formattedString
        doneSem.signal()
    }
}
let waitRes = doneSem.wait(timeout: .now() + 45)
if waitRes == .timedOut {
    fputs("Speech recognition timed out.\n", stderr)
    exit(12)
}
if let err = errMsg {
    fputs("\(err)\n", stderr)
    exit(13)
}
print(finalText)
"#;
    let _ = fs::write(&swift_src, code);
    let status = sanitized_helper_command("/usr/bin/swiftc")
        .args([
            "-O",
            "-framework",
            "Speech",
            "-framework",
            "Foundation",
            &swift_src.to_string_lossy(),
            "-o",
            &helper.to_string_lossy(),
        ])
        .status()
        .ok()?;
    let _ = fs::remove_file(&swift_src);
    if status.success() && helper.is_file() {
        Some(helper)
    } else {
        None
    }
}

/// Runs real energy segmentation + macOS Speech framework transcription (chunked for long audio).
/// Never fabricates template text as spoken transcript if recognition is unavailable.
pub fn transcribe_audio_file(
    path: &Path,
    data_dir: &Path,
    language: &str,
    pre_roll_ms: u32,
    redemption_ms: u32,
) -> TranscriptionReport {
    let samples = decode_pcm_16k_mono(path).unwrap_or_default();
    let intervals = segment_by_speech_energy(
        &samples,
        VAD_SAMPLE_RATE_DEFAULT,
        if pre_roll_ms > 0 {
            pre_roll_ms
        } else {
            VAD_PRE_ROLL_MS_DEFAULT
        },
        if redemption_ms > 0 {
            redemption_ms
        } else {
            VAD_REDEMPTION_MS_DEFAULT
        },
    );

    #[cfg(target_os = "macos")]
    {
        let locale = match language.to_lowercase().as_str() {
            "indonesian" | "id" => "id-ID",
            "mandarin" | "zh" => "zh-CN",
            "japanese" | "ja" => "ja-JP",
            "spanish" | "es" => "es-ES",
            "french" | "fr" => "fr-FR",
            "german" | "de" => "de-DE",
            _ => "en-US",
        };

        if let Some(helper) = ensure_speech_helper(data_dir) {
            let total_dur = samples.len() as f64 / VAD_SAMPLE_RATE_DEFAULT as f64;
            let mut chunks_out: Vec<TranscribedChunk> = Vec::new();
            let mut last_err: Option<String> = None;

            // Chunk into <= 45s windows for long files (e.g. podcasts)
            let chunk_spans: Vec<(f64, f64)> = if total_dur <= 45.0 {
                vec![(0.0, total_dur.max(0.1))]
            } else {
                let mut spans = Vec::new();
                let mut cur = 0.0;
                while cur < total_dur {
                    let end = (cur + 45.0).min(total_dur);
                    spans.push((cur, end));
                    cur = end;
                }
                spans
            };

            let tmp_dir = data_dir.join("tmp_asr");
            let _ = fs::create_dir_all(&tmp_dir);

            for (idx, (start, end)) in chunk_spans.iter().enumerate() {
                let target_file = if chunk_spans.len() == 1 {
                    path.to_path_buf()
                } else {
                    let slice_path = tmp_dir.join(format!("chunk_{idx}.wav"));
                    let s_idx = (*start * VAD_SAMPLE_RATE_DEFAULT as f64) as usize;
                    let e_idx =
                        ((*end * VAD_SAMPLE_RATE_DEFAULT as f64) as usize).min(samples.len());
                    if write_pcm16_wav(&slice_path, &samples[s_idx..e_idx], VAD_SAMPLE_RATE_DEFAULT)
                        .is_err()
                    {
                        continue;
                    }
                    slice_path
                };

                if let Ok(out) = sanitized_helper_command(&helper)
                    .arg(&target_file)
                    .arg(locale)
                    .output()
                {
                    if out.status.success() {
                        let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !txt.is_empty() {
                            // Align to overlapping energy intervals if present
                            let overlapping: Vec<&SpeechInterval> = intervals
                                .iter()
                                .filter(|iv| iv.end_sec > *start && iv.start_sec < *end)
                                .collect();
                            if overlapping.len() > 1 {
                                let words: Vec<&str> = txt.split_whitespace().collect();
                                let per = (words.len() / overlapping.len()).max(1);
                                for (k, iv) in overlapping.iter().enumerate() {
                                    let w_start = k * per;
                                    if w_start >= words.len() {
                                        break;
                                    }
                                    let w_end = if k + 1 == overlapping.len() {
                                        words.len()
                                    } else {
                                        ((k + 1) * per).min(words.len())
                                    };
                                    chunks_out.push(TranscribedChunk {
                                        start_sec: iv.start_sec,
                                        end_sec: iv.end_sec,
                                        text: words[w_start..w_end].join(" "),
                                        confidence: 0.90,
                                    });
                                }
                            } else {
                                let seg_start =
                                    overlapping.first().map(|iv| iv.start_sec).unwrap_or(*start);
                                let seg_end =
                                    overlapping.last().map(|iv| iv.end_sec).unwrap_or(*end);
                                chunks_out.push(TranscribedChunk {
                                    start_sec: seg_start,
                                    end_sec: seg_end,
                                    text: txt,
                                    confidence: 0.90,
                                });
                            }
                        }
                    } else {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        if !err.is_empty() {
                            last_err = Some(err);
                        }
                        break;
                    }
                }
            }
            let _ = fs::remove_dir_all(&tmp_dir);

            if !chunks_out.is_empty() {
                return TranscriptionReport {
                    chunks: chunks_out,
                    engine_note: format!(
                        "Transcribed with macOS Speech framework ({locale}, on-device preferred)."
                    ),
                    used_speech_framework: true,
                };
            }

            let reason = last_err.unwrap_or_else(|| {
                "macOS Speech framework returned no speech or requires permission in System Settings > Privacy & Security > Speech Recognition.".into()
            });
            return TranscriptionReport {
                chunks: Vec::new(),
                engine_note: reason,
                used_speech_framework: false,
            };
        }
    }

    #[cfg(not(target_os = "macos"))]
    let _ = (data_dir, language);

    TranscriptionReport {
        chunks: Vec::new(),
        engine_note: "Speech recognition helper unavailable on this platform.".into(),
        used_speech_framework: false,
    }
}

/// Writes normalized `f32` mono samples to a standard 16-bit PCM WAV file.
pub fn write_pcm16_wav(path: &Path, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer =
        hound::WavWriter::create(path, spec).map_err(|e| format!("WAV create failed: {e}"))?;
    for &s in samples {
        let clamped = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        writer
            .write_sample(clamped)
            .map_err(|e| format!("WAV write failed: {e}"))?;
    }
    writer
        .finalize()
        .map_err(|e| format!("WAV finalize failed: {e}"))
}

/// Real `cpal` native microphone recorder writing 16 kHz mono WAV + live RMS level atomic.
pub struct LiveMicRecorder {
    _stream: Option<cpal::Stream>,
    writer: Arc<Mutex<Option<hound::WavWriter<std::io::BufWriter<File>>>>>,
    pub output_path: PathBuf,
    pub active_device_name: String,
    pub level_bits: Arc<AtomicU32>,
    pub sample_count: Arc<AtomicU32>,
    pub paused: Arc<AtomicBool>,
    pub has_signal: Arc<AtomicBool>,
    pub active: Arc<AtomicBool>,
}

impl LiveMicRecorder {
    pub fn start(
        output_path: PathBuf,
        preferred_device_name: Option<&str>,
    ) -> Result<Self, String> {
        #[cfg(test)]
        if preferred_device_name == Some("fixture:silent-wav") {
            fs::create_dir_all(output_path.parent().unwrap()).unwrap();
            write_pcm16_wav(&output_path, &[0.; 16000], 16000)?;
            return Ok(Self {
                _stream: None,
                writer: Default::default(),
                output_path,
                active_device_name: "Silent fixture".into(),
                level_bits: Default::default(),
                sample_count: Arc::new(AtomicU32::new(16000)),
                paused: Default::default(),
                has_signal: Default::default(),
                active: Arc::new(AtomicBool::new(true)),
            });
        }
        let host = cpal::default_host();
        let requested = preferred_device_name
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "System Default Microphone");

        let device = if let Some(target_name) = requested {
            #[cfg(target_os = "macos")]
            let devs = host.devices();
            #[cfg(not(target_os = "macos"))]
            let devs = host.input_devices();
            let devs = devs
                .map_err(|e| format!("Failed to enumerate audio input devices: {e}"))?;
            let mut matched = None;
            for d in devs {
                if let Ok(n) = d.name() {
                    if n == target_name && d.default_input_config().is_ok() {
                        matched = Some(d);
                        break;
                    }
                }
            }
            matched.ok_or_else(|| {
                format!(
                    "Selected microphone device '{target_name}' was not found among available cpal input devices."
                )
            })?
        } else {
            host.default_input_device().ok_or_else(|| {
                "No microphone input device found. Grant microphone permission in System Settings > Privacy & Security > Microphone.".to_string()
            })?
        };

        let active_device_name = device
            .name()
            .unwrap_or_else(|_| "Default Input Device".to_string());
        let supported = device.default_input_config().map_err(|e| {
            format!(
                "Cannot open microphone device '{active_device_name}' ({e}). Check device availability and Microphone permission in System Settings > Privacy & Security > Microphone."
            )
        })?;
        let in_rate = supported.sample_rate().0;
        let in_channels = supported.channels() as usize;

        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Cannot create recordings dir: {e}"))?;
        }
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: VAD_SAMPLE_RATE_DEFAULT,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let wav_writer =
            hound::WavWriter::create(&output_path, spec).map_err(|e| format!("WAV create: {e}"))?;
        let writer = Arc::new(Mutex::new(Some(wav_writer)));
        let level_bits = Arc::new(AtomicU32::new(0));
        let sample_count = Arc::new(AtomicU32::new(0));
        let active = Arc::new(AtomicBool::new(true));

        let w_clone = writer.clone();
        let lvl_clone = level_bits.clone();
        let cnt_clone = sample_count.clone();
        let paused = Arc::new(AtomicBool::new(false));
        let pause_flag = paused.clone();
        let has_signal = Arc::new(AtomicBool::new(false));
        let signal = has_signal.clone();
        let act_clone = active.clone();

        let err_fn = |err| {
            let _ = err;
        };

        let handle_samples = move |mono: Vec<f32>| {
            if pause_flag.load(Ordering::Relaxed) || !act_clone.load(Ordering::Relaxed) {
                return;
            }
            let resampled = resample_linear(&mono, in_rate, VAD_SAMPLE_RATE_DEFAULT);
            if !resampled.is_empty() {
                let sum_sq: f32 = resampled.iter().map(|&x| x * x).sum();
                let rms = (sum_sq / resampled.len() as f32).sqrt().min(1.0);
                if rms > 0.003 {
                    signal.store(true, Ordering::Relaxed);
                }
                lvl_clone.store(rms.to_bits(), Ordering::Relaxed);
                if let Ok(mut guard) = w_clone.lock() {
                    if let Some(ref mut w) = *guard {
                        for &s in &resampled {
                            let i16_s = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                            let _ = w.write_sample(i16_s);
                        }
                        cnt_clone.fetch_add(resampled.len() as u32, Ordering::Relaxed);
                    }
                }
            }
        };

        let config: cpal::StreamConfig = supported.clone().into();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device
                .build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        let mono: Vec<f32> = data
                            .chunks(in_channels.max(1))
                            .map(|c| c.iter().sum::<f32>() / c.len() as f32)
                            .collect();
                        handle_samples(mono);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Failed to open microphone stream: {e}"))?,
            cpal::SampleFormat::I16 => device
                .build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        let mono: Vec<f32> = data
                            .chunks(in_channels.max(1))
                            .map(|c| {
                                c.iter().map(|&v| v as f32 / i16::MAX as f32).sum::<f32>()
                                    / c.len() as f32
                            })
                            .collect();
                        handle_samples(mono);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Failed to open microphone stream: {e}"))?,
            cpal::SampleFormat::U16 => device
                .build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        let mono: Vec<f32> = data
                            .chunks(in_channels.max(1))
                            .map(|c| {
                                c.iter()
                                    .map(|&v| (v as f32 / u16::MAX as f32) * 2.0 - 1.0)
                                    .sum::<f32>()
                                    / c.len() as f32
                            })
                            .collect();
                        handle_samples(mono);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Failed to open microphone stream: {e}"))?,
            other => {
                return Err(format!("Unsupported microphone sample format: {other:?}"));
            }
        };

        stream.play().map_err(|e| {
            format!(
                "Failed to start microphone capture ({e}). Grant Microphone access in System Settings > Privacy & Security > Microphone."
            )
        })?;

        Ok(Self {
            _stream: Some(stream),
            writer,
            output_path,
            active_device_name,
            level_bits,
            sample_count,
            active,
            paused,
            has_signal,
        })
    }

    pub fn current_level(&self) -> f32 {
        f32::from_bits(self.level_bits.load(Ordering::Relaxed))
    }

    pub fn elapsed_seconds(&self) -> f64 {
        self.sample_count.load(Ordering::Relaxed) as f64 / VAD_SAMPLE_RATE_DEFAULT as f64
    }

    pub fn stop(self) -> Result<(PathBuf, f64, u64), String> {
        self.active.store(false, Ordering::SeqCst);
        drop(self._stream);
        if let Ok(mut guard) = self.writer.lock() {
            if let Some(w) = guard.take() {
                w.finalize().map_err(|e| format!("WAV finalize: {e}"))?;
            }
        }
        let dur = self.sample_count.load(Ordering::Relaxed) as f64 / VAD_SAMPLE_RATE_DEFAULT as f64;
        let size = fs::metadata(&self.output_path)
            .map(|m| m.len())
            .unwrap_or(0);
        Ok((self.output_path, dur, size))
    }
}

// CPAL 0.15 creates an AudioUnit for every device during capability probing.
// Reading HAL properties avoids opening unrelated devices (including stale Bluetooth routes).
#[cfg(target_os = "macos")]
fn mac_devices(input: bool) -> Vec<crate::models::AudioDeviceInfo> {
    use core_foundation::{
        base::TCFType,
        string::{CFString, CFStringRef},
    };
    use coreaudio_sys::*;
    use std::{mem::size_of, ptr::null};

    let global = kAudioObjectPropertyScopeGlobal;
    let system = kAudioObjectSystemObject;
    let addr = |selector, scope| AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    // The caller must match the selector to the POD output type.
    unsafe fn read<T>(id: u32, property: AudioObjectPropertyAddress, out: &mut [T]) -> bool {
        let mut bytes = std::mem::size_of_val(out) as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                id,
                &property,
                0,
                null(),
                &mut bytes,
                out.as_mut_ptr().cast(),
            )
        };
        status == 0 && bytes as usize == std::mem::size_of_val(out)
    }
    let devices = addr(kAudioHardwarePropertyDevices, global);
    let mut size = 0;
    let mut results = Vec::new();
    // HAL returns an array of AudioObjectIDs, then a single default ID and
    // a stream description and owned CFString per matching device.
    unsafe {
        if AudioObjectGetPropertyDataSize(system, &devices, 0, null(), &mut size) != 0 || size == 0
        {
            return results;
        }
        let mut ids = vec![0u32; size as usize / size_of::<u32>()];
        if !read(system, devices, &mut ids) {
            return results;
        }
        let (scope, selector) = if input {
            (
                kAudioObjectPropertyScopeInput,
                kAudioHardwarePropertyDefaultInputDevice,
            )
        } else {
            (
                kAudioObjectPropertyScopeOutput,
                kAudioHardwarePropertyDefaultOutputDevice,
            )
        };
        let mut default = [0u32];
        read(system, addr(selector, global), &mut default);
        for id in ids {
            let mut format: [AudioStreamBasicDescription; 1] = std::mem::zeroed();
            if !read(
                id,
                addr(kAudioDevicePropertyStreamFormat, scope),
                &mut format,
            ) || format[0].mChannelsPerFrame == 0
            {
                continue;
            }
            let mut raw: [CFStringRef; 1] = [null()];
            if !read(id, addr(kAudioObjectPropertyName, global), &mut raw) || raw[0].is_null() {
                continue;
            }
            let name = CFString::wrap_under_create_rule(raw[0]).to_string();
            if name.trim().is_empty() || results.iter().any(|d| d.name == name) {
                continue;
            }
            results.push(crate::models::AudioDeviceInfo {
                name,
                sample_rate: Some(format[0].mSampleRate as u32),
                channels: Some(format[0].mChannelsPerFrame as u16),
                is_default: id == default[0],
                is_input: input,
            });
        }
    }
    results
}

#[cfg(target_os = "macos")]
pub fn enumerate_input_devices() -> Vec<crate::models::AudioDeviceInfo> {
    mac_devices(true)
}

#[cfg(target_os = "macos")]
pub fn enumerate_output_devices() -> Vec<crate::models::AudioDeviceInfo> {
    mac_devices(false)
}

#[cfg(not(target_os = "macos"))]
pub fn enumerate_input_devices() -> Vec<crate::models::AudioDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host.default_input_device().and_then(|d| d.name().ok());
    let mut out = Vec::new();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(name) = d.name() {
                if out
                    .iter()
                    .any(|x: &crate::models::AudioDeviceInfo| x.name == name)
                {
                    continue;
                }
                let (sample_rate, channels) = d
                    .default_input_config()
                    .map(|c| (Some(c.sample_rate().0), Some(c.channels())))
                    .unwrap_or((None, None));
                let is_default = default_name.as_deref() == Some(name.as_str());
                out.push(crate::models::AudioDeviceInfo {
                    name,
                    sample_rate,
                    channels,
                    is_default,
                    is_input: true,
                });
            }
        }
    }
    out
}

#[cfg(not(target_os = "macos"))]
pub fn enumerate_output_devices() -> Vec<crate::models::AudioDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host.default_output_device().and_then(|d| d.name().ok());
    let mut out = Vec::new();
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(name) = d.name() {
                if out
                    .iter()
                    .any(|x: &crate::models::AudioDeviceInfo| x.name == name)
                {
                    continue;
                }
                let (sample_rate, channels) = d
                    .default_output_config()
                    .map(|c| (Some(c.sample_rate().0), Some(c.channels())))
                    .unwrap_or((None, None));
                let is_default = default_name.as_deref() == Some(name.as_str());
                out.push(crate::models::AudioDeviceInfo {
                    name,
                    sample_rate,
                    channels,
                    is_default,
                    is_input: false,
                });
            }
        }
    }
    out
}

/// Loopback-only (`127.0.0.1:0`) HTTP server serving meeting audio files with `Range` support
/// so the WebView `<audio>` element can play and seek real files.
pub struct LoopbackAudioServer {
    pub port: u16,
    pub file_map: Arc<Mutex<HashMap<String, PathBuf>>>,
}

fn content_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "m4a" | "mp4" => "audio/mp4",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "aiff" | "aif" => "audio/aiff",
        "webm" => "audio/webm",
        "mov" => "video/quicktime",
        _ => "application/octet-stream",
    }
}

impl LoopbackAudioServer {
    pub fn start() -> Result<Self, String> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| format!("Failed to bind loopback audio server: {e}"))?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| "Could not determine audio server port".to_string())?;
        let file_map: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::new(Mutex::new(HashMap::new()));
        let map_clone = file_map.clone();

        thread::spawn(move || {
            for request in server.incoming_requests() {
                let url = request.url().to_string();
                let key = url
                    .trim_start_matches("/audio/")
                    .split('?')
                    .next()
                    .unwrap_or("");
                let target_path = map_clone.lock().ok().and_then(|m| m.get(key).cloned());

                let Some(path) = target_path.filter(|p| p.is_file()) else {
                    let _ = request.respond(
                        tiny_http::Response::from_string("Not found").with_status_code(404),
                    );
                    continue;
                };

                let Ok(mut file) = File::open(&path) else {
                    let _ = request.respond(
                        tiny_http::Response::from_string("Read error").with_status_code(500),
                    );
                    continue;
                };
                let total_len = file.metadata().map(|m| m.len()).unwrap_or(0);
                let ctype = content_type_for_path(&path);

                let range_hdr = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Range"))
                    .map(|h| h.value.as_str().to_string());

                if let Some(r) = range_hdr.and_then(|s| s.strip_prefix("bytes=").map(String::from))
                {
                    let mut parts = r.split('-');
                    let start = parts
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    let end = parts
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or_else(|| total_len.saturating_sub(1))
                        .min(total_len.saturating_sub(1));
                    if start <= end && start < total_len {
                        let len = (end - start + 1) as usize;
                        let mut buf = vec![0u8; len];
                        let _ = file.seek(SeekFrom::Start(start));
                        let _ = file.read_exact(&mut buf);
                        let resp = tiny_http::Response::from_data(buf)
                            .with_status_code(206)
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Type"[..],
                                    ctype.as_bytes(),
                                )
                                .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(&b"Accept-Ranges"[..], &b"bytes"[..])
                                    .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Access-Control-Allow-Origin"[..],
                                    &b"*"[..],
                                )
                                .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Range"[..],
                                    format!("bytes {start}-{end}/{total_len}").as_bytes(),
                                )
                                .unwrap(),
                            );
                        let _ = request.respond(resp);
                        continue;
                    }
                }

                let mut buf = Vec::new();
                let _ = file.read_to_end(&mut buf);
                let resp = tiny_http::Response::from_data(buf)
                    .with_status_code(200)
                    .with_header(
                        tiny_http::Header::from_bytes(&b"Content-Type"[..], ctype.as_bytes())
                            .unwrap(),
                    )
                    .with_header(
                        tiny_http::Header::from_bytes(&b"Accept-Ranges"[..], &b"bytes"[..])
                            .unwrap(),
                    )
                    .with_header(
                        tiny_http::Header::from_bytes(
                            &b"Access-Control-Allow-Origin"[..],
                            &b"*"[..],
                        )
                        .unwrap(),
                    );
                let _ = request.respond(resp);
            }
        });

        Ok(Self { port, file_map })
    }

    pub fn register_meeting_audio(&self, meeting_id: &str, path: PathBuf) {
        if let Ok(mut m) = self.file_map.lock() {
            m.insert(meeting_id.to_string(), path);
        }
    }

    pub fn url_for(&self, meeting_id: &str) -> String {
        format!("http://127.0.0.1:{}/audio/{meeting_id}", self.port)
    }
}

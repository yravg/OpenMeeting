// Teams capture is opt-in per recording. The native helper has no video output.
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub struct TeamsCapture {
    child: Child,
    raw: PathBuf,
    retain: bool,
}

impl TeamsCapture {
    pub fn prepare(wav: &Path) -> Result<Self, String> {
        let helper = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("teams_audio");
        if !cfg!(target_os = "macos") || !helper.is_file() {
            return Err(
                "Teams audio requires the packaged OpenMeeting app on macOS 13 or newer.".into(),
            );
        }
        let raw = wav.with_extension("teams.pcm");
        fs::create_dir_all(raw.parent().unwrap()).map_err(|e| e.to_string())?;
        let mut opts = File::options();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&raw).map_err(|e| e.to_string())?;
        let child = Command::new(helper)
            .arg(&raw)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| {
                let _ = fs::remove_file(&raw);
                format!("Cannot open Teams audio: {e}")
            })?;
        let mut capture = Self {
            child,
            raw,
            retain: false,
        };
        let pipe = capture.child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(pipe).read_line(&mut line);
            let _ = tx.send(line);
        });
        match rx.recv_timeout(Duration::from_secs(15)){
            Ok(line) if line.trim()=="READY"=>Ok(capture),
            Ok(line) if !line.trim().is_empty()=>Err(line.trim().to_owned()),
            _=>Err("Teams capture did not start. Check macOS Screen & System Audio Recording permissions and retry.".into())
        }
    }

    pub fn interrupted(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    pub fn begin(&mut self) -> Result<(), String> {
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"START\n")
            .map_err(|e| format!("Teams capture failed: {e}"))
    }
    pub fn pause(&mut self, paused: bool) -> Result<(), String> {
        let command = if paused { "PAUSE\n" } else { "RESUME\n" };
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(command.as_bytes())
            .map_err(|e| format!("Teams connection interrupted: {e}"))
    }
    pub fn request_stop(&mut self) {
        self.retain = true;
        drop(self.child.stdin.take());
    }

    pub fn stop(&mut self) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            match self.child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        false
    }
    pub fn finish(mut self, wav: &Path, complete: bool) -> String {
        match mix(wav, &self.raw) {
            Ok(true) => {
                self.retain = false;
                if complete {
                    "Microphone + Teams audio".into()
                } else {
                    "Teams capture interrupted. Mixed available audio with microphone".into()
                }
            }
            Ok(false) => {
                self.retain = false;
                "No audible Teams signal received. Saved microphone only".into()
            }
            Err(e) => {
                format!("Microphone saved. Teams mix failed ({e}). Raw audio retained beside WAV")
            }
        }
    }
}

impl Drop for TeamsCapture {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if !self.retain {
            let _ = fs::remove_file(&self.raw);
        }
    }
}

// Stream both tracks to a sibling WAV. Replace the original only after finalization.
fn mix(wav: &Path, raw: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let mut remote = BufReader::new(File::open(raw)?);
    let mut mic = hound::WavReader::open(wav)?;
    let spec = mic.spec();
    if spec.channels != 1 || spec.sample_rate != 16000 || spec.bits_per_sample != 16 {
        return Err("Expected 16 kHz mono PCM".into());
    }
    let n = remote.get_ref().metadata()?.len() / 2;
    let count = n.max(mic.len() as u64);
    let tmp = wav.with_extension("mix.wav");
    let mut out = hound::WavWriter::create(&tmp, spec)?;
    let mut local = mic.samples::<i16>();
    let mut signal = 0;
    for i in 0..count {
        let a = local.next().transpose()?.unwrap_or(0);
        let mut bytes = [0; 2];
        if i < n {
            remote.read_exact(&mut bytes)?;
        }
        let b = i16::from_le_bytes(bytes);
        if b.unsigned_abs() > 32 {
            signal += 1;
        }
        out.write_sample(((a as i32 + b as i32) / 2) as i16)?;
    }
    out.finalize()?;
    drop(mic);
    if signal < 160 {
        fs::remove_file(tmp)?;
        return Ok(false);
    }
    fs::rename(tmp, wav)?;
    Ok(true)
}

/// Decode both channels before mixdown. Keep the original microphone WAV and
/// Teams sidecar intact until the playback mix has been finalized.
pub fn decode_tracks(
    wav: &Path,
    dir: &Path,
    cfg: &crate::models::TranscriptionConfig,
) -> Result<(crate::audio::TranscriptionReport, Vec<bool>), String> {
    let raw = wav.with_extension("teams.pcm");
    let remote = raw.with_extension("wav");
    let mut input = BufReader::new(File::open(raw).map_err(|e| e.to_string())?);
    let len = input.get_ref().metadata().map_err(|e| e.to_string())?.len();
    let mut opts = File::options();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let output = opts.open(&remote).map_err(|e| e.to_string())?;
    let result = (|| -> Result<_, String> {
        let mut writer = hound::WavWriter::new(
            std::io::BufWriter::new(output),
            hound::WavSpec {
                channels: 1,
                sample_rate: 16000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .map_err(|e| e.to_string())?;
        let mut signal = 0usize;
        for _ in 0..len / 2 {
            let mut pair = [0; 2];
            input.read_exact(&mut pair).map_err(|e| e.to_string())?;
            let sample = i16::from_le_bytes(pair);
            signal += usize::from(sample.unsigned_abs() > 32);
            writer.write_sample(sample).map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())?;
        if signal < 160 {
            return Err("No Teams signal".into());
        }
        let decode = |path: &Path| {
            crate::whisper::transcribe_with_local_whisper(
                path,
                dir,
                &cfg.whisper_binary_path,
                &cfg.whisper_models_dir,
                &cfg.model,
                &cfg.language,
            )
        };
        let mut mic = decode(wav)?;
        let guest = decode(&remote)?;
        let counts = (mic.chunks.len(), guest.chunks.len());
        let mut rows: Vec<_> = mic
            .chunks
            .into_iter()
            .map(|c| (c, false))
            .chain(guest.chunks.into_iter().map(|c| (c, true)))
            .collect();
        rows.sort_by(|a, b| a.0.start_sec.total_cmp(&b.0.start_sec));
        let (chunks, sources) = rows.into_iter().unzip();
        mic.chunks = chunks;
        mic.engine_note = format!(
            "Separate local transcripts · Microphone {} segments · Teams {} segments",
            counts.0, counts.1
        );
        if counts.0 == 0 || counts.1 == 0 {
            mic.engine_note.push_str(". Speech missing from one or both sources. Check playback before relying on the summary.");
        }
        Ok((mic, sources))
    })();
    let _ = fs::remove_file(remote);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mix_preserves_both_tracks_overlap_and_tail() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("meeting.wav");
        let raw = dir.path().join("teams.pcm");
        crate::audio::write_pcm16_wav(&wav, &vec![0.5; 320], 16000).unwrap();
        let original = fs::read(&wav).unwrap();
        fs::write(&raw, [0; 960]).unwrap();
        assert!(!mix(&wav, &raw).unwrap());
        assert_eq!(fs::read(&wav).unwrap(), original);
        let mut bytes = vec![0; 320];
        for _ in 0..320 {
            bytes.extend(24000i16.to_le_bytes());
        }
        fs::write(&raw, bytes).unwrap();
        assert!(mix(&wav, &raw).unwrap());
        let samples = hound::WavReader::open(wav)
            .unwrap()
            .into_samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(samples.len(), 480);
        assert!((samples[0] - 8192).abs() <= 1);
        assert!((samples[160] - 20192).abs() <= 1);
        assert_eq!(samples[479], 12000);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "requires macOS voices, ffmpeg, Whisper and local Qwen models"]
fn dual_source_summary_benchmark() {
    use crate::{audio::*, engine::format_duration, models::*};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let synth = |voice: &str, text: &str| {
        let p = dir.join(format!("{voice}.aiff"));
        assert!(Command::new("/usr/bin/say")
            .arg("-v")
            .arg(voice)
            .arg("-o")
            .arg(&p)
            .arg(text)
            .status()
            .unwrap()
            .success());
        decode_pcm_16k_mono(&p).unwrap()
    };
    let mic=synth("Samantha","We decided to use the north port for the new equipment. Sarah will send the shipping plan by Friday.");
    let guest = synth(
        "Daniel",
        "The inspection is complete. David will send the inspection report by Wednesday.",
    );
    let wav = dir.join("dual.wav");
    write_pcm16_wav(&wav, &mic, 16000).unwrap();
    let raw = wav.with_extension("teams.pcm");
    let mut bytes = vec![0u8; 32000 * 3];
    bytes.extend(
        guest
            .iter()
            .flat_map(|v| ((*v * 32767.) as i16).to_le_bytes()),
    );
    fs::write(&raw, bytes).unwrap();
    let mut data = AppData::default_with_recordings_dir(String::new());
    data.transcription.model = "ggml-large-v3-turbo.bin".into();
    data.summary.model = "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf".into();
    let (report, remote) = decode_tracks(&wav, dir, &data.transcription).unwrap();
    assert!(report
        .chunks
        .iter()
        .zip(&remote)
        .any(|(c, guest)| *guest && c.start_sec >= 2.79));
    assert!(mix(&wav, &raw).unwrap());
    let playback = decode_pcm_16k_mono(&wav).unwrap();
    assert_eq!(playback.len(), mic.len().max(48000 + guest.len()));
    for i in 0..playback.len() {
        let expected = (mic.get(i).copied().unwrap_or(0.)
            + i.checked_sub(48000)
                .and_then(|j| guest.get(j))
                .copied()
                .unwrap_or(0.))
            / 2.;
        assert!((playback[i] - expected).abs() < 0.0002);
    }
    let m = &mut data.meetings[0];
    m.title = "Logistics meeting".into();
    m.summary = None;
    m.audio_path = Some(wav.display().to_string());
    m.segments = report
        .chunks
        .iter()
        .enumerate()
        .map(|(i, row)| TranscriptSegment {
            id: i as u64 + 1,
            timestamp: format_duration(row.start_sec),
            audio_start_time: row.start_sec,
            audio_end_time: row.end_sec,
            speaker_key: format!("SPEAKER_0{}", remote[i] as u8),
            speaker_name: if remote[i] { "Guest" } else { "You" }.into(),
            text: row.text.clone(),
            confidence: row.confidence,
            hand_edited_speaker: false,
        })
        .collect();
    let transcript = |speaker: &str| {
        m.segments
            .iter()
            .filter(|s| s.speaker_name == speaker)
            .map(|s| s.text.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ")
    };
    println!("Mic {}\nTeams {}", transcript("You"), transcript("Guest"));
    for word in ["sarah", "friday", "north"] {
        assert!(transcript("You").contains(word));
    }
    for word in ["david", "wednesday", "inspection"] {
        assert!(transcript("Guest").contains(word));
    }
    let template = data
        .templates
        .iter()
        .find(|t| t.id == "standard_meeting")
        .unwrap();
    let result = crate::llm::generate_local_llm_summary(m, template, &data.summary, None).unwrap();
    println!("{}", result.markdown);
    assert!(!result.is_deterministic_local);
    for (owner, deadline) in [("sarah", "friday"), ("david", "wednesday")] {
        assert!(result
            .markdown
            .to_lowercase()
            .lines()
            .any(|l| l.starts_with('|') && l.contains(owner) && l.contains(deadline)));
    }
}

/// Replay saved tracks without launching capture helpers or writing to the source folder.
#[cfg(test)]
#[test]
#[ignore = "requires OPENMEETING_REPLAY_DIR, ffmpeg and local Whisper"]
fn replay_saved_tracks() {
    let source = PathBuf::from(std::env::var_os("OPENMEETING_REPLAY_DIR").unwrap());
    let root = tempfile::tempdir().unwrap();
    let wav = root.path().join("local.wav");
    let raw = wav.with_extension("teams.pcm");
    for (file, dest, format) in [
        ("audio_mic_post_aec.mp4", &wav, "wav"),
        ("audio_system.mp4", &raw, "s16le"),
    ] {
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(source.join(file))
            .args([
                "-vn",
                "-af",
                crate::audio::PLAYBACK_RESAMPLE,
                "-ac",
                "1",
                "-f",
                format
            ])
            .arg(dest)
            .status()
            .unwrap()
            .success());
        let seconds = crate::audio::probe_audio_metadata(&source.join(file))
            .unwrap()
            .duration_seconds
            .unwrap();
        let samples = if format == "wav" {
            u64::from(hound::WavReader::open(dest).unwrap().len())
        } else {
            fs::metadata(dest).unwrap().len() / 2
        };
        let drift = samples as f64 / 16000. - seconds;
        println!("{file}: {seconds:.3}s, decoded drift {drift:.3}s");
        assert!(drift.abs() < 0.15);
    }
    let mut cfg = crate::models::AppData::default_with_recordings_dir(String::new()).transcription;
    cfg.model = std::env::var("OPENMEETING_REPLAY_MODEL").unwrap_or("ggml-base.en.bin".into());
    let expected = u64::from(hound::WavReader::open(&wav).unwrap().len())
        .max(fs::metadata(&raw).unwrap().len() / 2);
    let (report, sources) = decode_tracks(&wav, root.path(), &cfg).unwrap();
    assert_eq!(report.chunks.len(), sources.len());
    assert!(report
        .chunks
        .windows(2)
        .all(|w| w[0].start_sec <= w[1].start_sec));
    let duration = expected as f64 / 16000.;
    let mut counts = [[0; 3]; 2];
    let mut covered = [false; 3];
    for (row, remote) in report.chunks.iter().zip(sources) {
        assert!(0. <= row.start_sec && row.start_sec <= row.end_sec && row.end_sec <= duration);
        if !row.text.trim().is_empty() {
            for (i, seen) in covered.iter_mut().enumerate() {
                *seen |= row.start_sec < duration * (i + 1) as f64 / 3.
                    && row.end_sec > duration * i as f64 / 3.;
            }
            counts[remote as usize][((row.start_sec * 3. / duration) as usize).min(2)] += 1;
        }
    }
    println!(
        "{duration:.2}s, segments by third, local {:?}, remote {:?}",
        counts[0], counts[1]
    );
    assert!(counts.iter().all(|track| track.iter().sum::<usize>() > 0));
    assert!(covered.into_iter().all(|seen| seen));
    assert!(mix(&wav, &raw).unwrap());
    assert_eq!(
        u64::from(hound::WavReader::open(wav).unwrap().len()),
        expected
    );
}

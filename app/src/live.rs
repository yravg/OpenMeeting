// Preview only. The complete recording is transcribed again after Stop.
use crate::{
    audio::write_pcm16_wav, models::TranscriptionConfig, whisper::transcribe_with_local_whisper,
};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

#[derive(Clone, Debug, serde::Serialize)]
pub struct Line {
    pub at: f64,
    pub speaker: String,
    pub text: String,
}

#[derive(Default, Clone, Debug, serde::Serialize)]
pub struct Preview {
    pub lines: Vec<Line>,
    pub warning: Option<String>,
    pub teams_signal: bool,
}

pub struct Live {
    pub preview: Arc<Mutex<Preview>>,
    running: Arc<AtomicBool>,
}
impl Drop for Live {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}

fn read_pcm(path: &Path, start: u64, header: u64, len: usize) -> std::io::Result<Vec<f32>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(header + start * 2))?;
    let mut raw = vec![0; len * 2];
    let read = f.read(&mut raw)?;
    Ok(raw[..read]
        .chunks_exact(2)
        .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
        .collect())
}

impl Live {
    pub fn start(wav: PathBuf, teams: bool, dir: PathBuf, cfg: TranscriptionConfig) -> Self {
        let preview = Arc::new(Mutex::new(Preview::default()));
        let running = Arc::new(AtomicBool::new(true));
        let state = Self {
            preview: preview.clone(),
            running: running.clone(),
        };
        std::thread::spawn(move || {
            let mut start = 0u64;
            let raw = wav.with_extension("teams.pcm");
            let temp = dir.join(format!(
                "live-{}-{}",
                std::process::id(),
                wav.file_stem().unwrap().to_string_lossy()
            ));
            if fs::create_dir(&temp).is_err() {
                return;
            }
            let part = temp.join("preview.wav");
            while running.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(250));
                let available = fs::metadata(&wav)
                    .map(|m| m.len().saturating_sub(44) / 2)
                    .unwrap_or(0);
                if available < start + 64000 {
                    continue;
                }
                let count = (available - start).min(160000) as usize;
                for (source, path, header) in [("You", &wav, 44), ("Guest", &raw, 0)] {
                    if !running.load(Ordering::Acquire) || (header == 0 && !teams) {
                        break;
                    }
                    let Ok(samples) = read_pcm(path, start, header, count) else {
                        continue;
                    };
                    if samples.iter().filter(|x| x.abs() > 0.003).take(100).count() < 100 {
                        continue;
                    }
                    if header == 0 {
                        preview.lock().unwrap().teams_signal = true;
                    }
                    let result = write_pcm16_wav(&part, &samples, 16000).and_then(|_| {
                        transcribe_with_local_whisper(
                            &part,
                            &temp,
                            &cfg.whisper_binary_path,
                            &cfg.whisper_models_dir,
                            &cfg.model,
                            &cfg.language,
                        )
                    });
                    let mut current = preview.lock().unwrap();
                    match result {
                        Ok(report) => {
                            current.warning = None;
                            for c in report.chunks {
                                current.lines.push(Line {
                                    at: start as f64 / 16000.0 + c.start_sec,
                                    speaker: source.into(),
                                    text: c.text,
                                });
                            }
                            current.lines.sort_by(|a, b| a.at.total_cmp(&b.at));
                            let excess = current.lines.len().saturating_sub(200);
                            current.lines.drain(..excess);
                        }
                        Err(e) => current.warning = Some(e),
                    }
                }
                start += count as u64;
            }
            let _ = fs::remove_dir_all(temp);
        });
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamped_two_source_preview() {
        let fixture = crate::whisper::default_whisper_base_dir().join("fixtures/sp_LDC93S1.wav");
        let mut cfg =
            crate::models::AppData::default_with_recordings_dir(String::new()).transcription;
        cfg.model = "ggml-base.en.bin".into();
        if !fixture.is_file()
            || !Path::new(&cfg.whisper_models_dir)
                .join(&cfg.model)
                .is_file()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("test.wav");
        let mut speech = crate::audio::decode_pcm_16k_mono(&fixture).unwrap();
        speech.resize(64000, 0.);
        let mut both = speech.clone();
        both.resize(128000, 0.);
        write_pcm16_wav(&wav, &both, 16000).unwrap();
        let mut raw = vec![0; 128000];
        raw.extend(
            speech
                .iter()
                .flat_map(|v| ((*v * 32767.) as i16).to_le_bytes()),
        );
        fs::write(wav.with_extension("teams.pcm"), raw).unwrap();
        let (final_report, channels) = crate::teams::decode_tracks(&wav, dir.path(), &cfg).unwrap();
        assert_eq!(channels.len(), final_report.chunks.len());
        assert_eq!(channels.first(), Some(&false));
        assert_eq!(channels.last(), Some(&true));
        assert!(!wav.with_extension("teams.wav").exists());
        let live = Live::start(wav, true, dir.path().to_owned(), cfg);
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(100));
            let p = live.preview.lock().unwrap();
            if p.lines
                .iter()
                .any(|l| l.speaker == "You" && l.text.contains("greasy"))
                && p.lines
                    .iter()
                    .any(|l| l.speaker == "Guest" && l.text.contains("greasy"))
                && p.teams_signal
            {
                return;
            }
        }
        panic!("Missing captions: {:?}", live.preview.lock().unwrap());
    }
}

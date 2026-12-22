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

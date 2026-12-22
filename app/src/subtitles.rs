use crate::models::TranscriptSegment;
fn stamp(ms: u64, sep: char) -> String {
    format!(
        "{:02}:{:02}:{:02}{sep}{:03}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}
fn plain(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
pub fn render(segments: &[TranscriptSegment], web: bool) -> Result<String, String> {
    let sep = if web { '.' } else { ',' };
    let mut out = if web {
        String::from("WEBVTT\n\n")
    } else {
        String::new()
    };
    let mut cues: Vec<_> = segments
        .iter()
        .filter(|s| !s.text.trim().is_empty())
        .collect();
    if cues.is_empty() {
        return Err("Transcribe audio before exporting captions.".into());
    }
    cues.sort_by(|a, b| a.audio_start_time.total_cmp(&b.audio_start_time));
    for (i, s) in cues.iter().enumerate() {
        if !s.audio_start_time.is_finite()
            || !s.audio_end_time.is_finite()
            || s.audio_start_time < 0.0
        {
            return Err("Invalid subtitle timestamp".into());
        }
        let start = (s.audio_start_time * 1000.).round() as u64;
        let end = (s.audio_end_time * 1000.).round() as u64;
        let end = if end <= start {
            start.saturating_add(1000)
        } else {
            end
        };
        if !web {
            out.push_str(&format!("{}\n", i + 1));
        }
        out.push_str(&format!("{} --> {}\n", stamp(start, sep), stamp(end, sep)));
        if !s.speaker_name.trim().is_empty() {
            out.push_str(&format!("{}: ", plain(&s.speaker_name)));
        }
        out.push_str(&plain(&s.text));
        out.push_str("\n\n");
    }
    Ok(out)
}
#[test]
fn cues_are_ordered_escaped_and_timed() {
    let mut data = crate::models::AppData::default_with_recordings_dir(String::new());
    let segs = &mut data.meetings[0].segments;
    segs[0].audio_start_time = 3601.125;
    segs[0].text = "A\n\n--> <b>".into();
    let v = render(segs, true).unwrap();
    assert!(v.starts_with("WEBVTT\n\n"));
    assert!(v.contains("01:00:01.125 --> 01:00:02.125"));
    assert!(v.ends_with("A --&gt; &lt;b&gt;\n\n"));
    let s = render(segs, false).unwrap();
    assert!(s.starts_with("1\n") && s.contains("01:00:01,125"));
    assert!(render(&[], true).is_err());
}

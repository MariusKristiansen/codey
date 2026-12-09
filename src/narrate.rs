//! A narrator for demo scenes: each line is voiced by fal's Gemini TTS and
//! word-timed by fal's Whisper once, cached by its text, voice and direction;
//! the scene shows it as captions while recording, and the voice is mixed into
//! the video afterwards, at the moments the lines were said.

use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const TTS: &str = "fal-ai/gemini-3.1-flash-tts";
const WHISPER: &str = "fal-ai/whisper";
const PHRASE_WORDS: usize = 12;

pub struct Voice {
    pub name: String,
    pub style: String,
}

pub struct Line {
    pub mp3: PathBuf,
    pub length: f64,
    /// Start, end and text of each caption, in seconds from the line's start.
    pub phrases: Vec<(f64, f64, String)>,
}

fn cache_dir() -> PathBuf {
    crate::demo::state_dir().join("voice")
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

fn fal(endpoint: &str, body: &Value) -> Result<Value, String> {
    let key_file = PathBuf::from(crate::state::home_dir()).join(".config/fal/key");
    let key = std::fs::read_to_string(&key_file).map_err(|e| format!("{}: {e}", key_file.display()))?;
    std::fs::create_dir_all(cache_dir()).map_err(|e| e.to_string())?;
    let body_file = cache_dir().join(format!("request-{}.json", std::process::id()));
    std::fs::write(&body_file, body.to_string()).map_err(|e| e.to_string())?;
    let mut child = Command::new("curl")
        .args(["-sS", "--fail-with-body", "--max-time", "600", "-H", "@-", "-H", "Content-Type: application/json", "--data-binary"])
        .arg(format!("@{}", body_file.display()))
        .arg(format!("https://fal.run/{endpoint}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    child
        .stdin
        .take()
        .ok_or("curl has no input")?
        .write_all(format!("Authorization: Key {}\n", key.trim()).as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&body_file);
    let out = out?;
    if !out.status.success() {
        return Err(format!("{endpoint}: {}{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("{endpoint}: {e}"))
}

fn length(file: &Path) -> Result<f64, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    String::from_utf8_lossy(&out.stdout).trim().parse().map_err(|_| format!("can't read the length of {}", file.display()))
}

fn files(text: &str, voice: &Voice) -> (PathBuf, PathBuf) {
    let key = format!("{:016x}", fnv(&format!("{}\n{}\n{text}", voice.name, voice.style)));
    (cache_dir().join(format!("{key}.mp3")), cache_dir().join(format!("{key}.words.json")))
}

pub fn cached(text: &str, voice: &Voice) -> bool {
    let (mp3, words) = files(text, voice);
    mp3.exists() && words.exists()
}

/// The line as audio and word timings, voicing it first unless cached.
pub fn line(text: &str, voice: &Voice) -> Result<Line, String> {
    let (mp3, words) = files(text, voice);
    let expected = text.split_whitespace().count();
    let mut chunks = Value::Null;
    for _ in 0..4 {
        if !mp3.exists() || !words.exists() {
            voice_line(text, voice, &mp3, &words)?;
        }
        chunks = serde_json::from_str(&std::fs::read_to_string(&words).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if !reads_extra(chunks.as_array().map_or(0, Vec::len), expected) {
            break;
        }
        let _ = std::fs::remove_file(&mp3);
        let _ = std::fs::remove_file(&words);
        chunks = Value::Null;
    }
    if chunks.is_null() {
        return Err(format!("the voice keeps saying more than the line (its style, probably): \"{text}\""));
    }
    let times: Vec<(f64, f64)> = chunks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["timestamp"][0].as_f64()?, c["timestamp"][1].as_f64()?)))
        .collect();
    let length = length(&mp3)?;
    Ok(Line { phrases: phrases(text, &times, length), mp3, length })
}

/// Gemini's TTS now and then reads its style instructions aloud before the
/// line; the transcript then has clearly more words than the text.
fn reads_extra(heard: usize, expected: usize) -> bool {
    heard > expected + 3 + expected / 5
}

fn voice_line(text: &str, voice: &Voice, mp3: &std::path::Path, words: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(cache_dir()).map_err(|e| e.to_string())?;
    let mut body = json!({ "prompt": text, "text": text, "voice": voice.name });
    if !voice.style.is_empty() {
        body["style_instructions"] = voice.style.clone().into();
    }
    let out = fal(TTS, &body)?;
    let url = out["audio"]["url"].as_str().ok_or("the voice came back without audio")?;
    let got = Command::new("curl").args(["-sS", "--fail", "-o"]).arg(mp3).arg(url).status().map_err(|e| e.to_string())?;
    if !got.success() {
        return Err("downloading the voice failed".into());
    }
    let audio = std::fs::read(mp3).map_err(|e| e.to_string())?;
    let timed = fal(WHISPER, &json!({ "audio_url": format!("data:audio/mpeg;base64,{}", base64(&audio)), "task": "transcribe", "chunk_level": "word", "language": "en" }))?;
    std::fs::write(words, timed["chunks"].to_string()).map_err(|e| e.to_string())
}

/// Split the line into captions at punctuation (or every few words), timed by
/// the transcript's words when they line up with the text's, else by length.
pub fn phrases(text: &str, times: &[(f64, f64)], length: f64) -> Vec<(f64, f64, String)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut sentences: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    for (i, w) in words.iter().enumerate() {
        if w.ends_with(['.', '?', '!']) || i + 1 == words.len() {
            sentences.push((start, i + 1));
            start = i + 1;
        }
    }
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in sentences {
        if b - a <= PHRASE_WORDS {
            merged.push((a, b));
            continue;
        }
        let mut from = a;
        for (i, word) in words.iter().enumerate().take(b).skip(a) {
            let clause = word.ends_with([',', ':', ';']) && i + 1 - from >= 3 && b - (i + 1) >= 3;
            if clause || i + 1 - from >= PHRASE_WORDS || i + 1 == b {
                merged.push((from, i + 1));
                from = i + 1;
            }
        }
    }
    let total: usize = words.iter().map(|w| w.len() + 1).sum();
    let by_length = |i: usize| words[..i].iter().map(|w| w.len() + 1).sum::<usize>() as f64 / total.max(1) as f64 * length;
    let at = |i: usize, end: bool| -> f64 {
        if times.len() == words.len() {
            if end { times[i - 1].1 } else { times[i].0 }
        } else {
            by_length(i)
        }
    };
    merged.iter().map(|&(a, b)| (at(a, false), at(b, true), words[a..b].join(" "))).collect()
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Mix the lines into the video, each starting at its offset in seconds.
pub fn mix(video: &str, lines: &[(f64, PathBuf)]) -> Result<(), String> {
    if lines.is_empty() {
        return Ok(());
    }
    let out = format!("{video}.voiced.mp4");
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error", "-i", video]);
    let mut filter = String::new();
    for (i, (at, mp3)) in lines.iter().enumerate() {
        cmd.arg("-i").arg(mp3);
        let ms = (at * 1000.0).max(0.0) as u64;
        filter.push_str(&format!("[{}:a]aresample=48000,adelay={ms}:all=1[a{i}];", i + 1));
    }
    for i in 0..lines.len() {
        filter.push_str(&format!("[a{i}]"));
    }
    filter.push_str(&format!("amix=inputs={}:normalize=0:duration=longest[voice]", lines.len()));
    cmd.args(["-filter_complex", &filter, "-map", "0:v", "-map", "[voice]", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", &out]);
    let status = cmd.status().map_err(|e| format!("ffmpeg: {e}"))?;
    if !status.success() {
        return Err("mixing the narration failed".into());
    }
    std::fs::rename(&out, video).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_break_at_punctuation() {
        let text = "This is codey: a terminal made for Claude Code. Every tab is a session.";
        let p = phrases(text, &[], 10.0);
        let texts: Vec<&str> = p.iter().map(|x| x.2.as_str()).collect();
        assert_eq!(texts, vec!["This is codey: a terminal made for Claude Code.", "Every tab is a session."]);
        assert!(p[0].0 == 0.0 && p[1].1 > 9.9);
        let long = phrases("Every tab is a session, and the tabs come back after a restart.", &[], 5.0);
        assert_eq!(long.iter().map(|x| x.2.as_str()).collect::<Vec<_>>(), vec!["Every tab is a session,", "and the tabs come back after a restart."]);
    }

    #[test]
    fn phrases_use_word_times() {
        let times = [(0.5, 0.7), (0.8, 1.0), (1.4, 1.6), (1.7, 2.0)];
        let p = phrases("One two. Three four.", &times, 3.0);
        assert_eq!(p, vec![(0.5, 1.0, "One two.".to_string()), (1.4, 2.0, "Three four.".to_string())]);
        let p = phrases("Alpha beta gamma. Delta epsilon zeta.", &[(0.0, 0.2), (0.3, 0.5), (0.6, 0.9), (1.2, 1.4), (1.5, 1.7), (1.8, 2.1)], 2.5);
        assert_eq!(p[1].0, 1.2);
    }

    #[test]
    fn extra_words_mean_the_style_was_read() {
        assert!(!reads_extra(7, 7));
        assert!(!reads_extra(9, 7));
        assert!(reads_extra(22, 7));
    }

    #[test]
    fn base64_matches() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }
}

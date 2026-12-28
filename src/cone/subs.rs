//! Subtitle files: SRT, WebVTT and ASS/SSA, as plain timed text.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

pub const EXTENSIONS: [&str; 4] = ["srt", "vtt", "ass", "ssa"];

pub fn load(path: &Path) -> std::io::Result<Vec<Cue>> {
    Ok(parse(&decode(&std::fs::read(path)?)))
}

/// UTF-8, UTF-16 with a mark, otherwise Windows' western characters.
fn decode(bytes: &[u8]) -> String {
    let wide = |rest: &[u8], big: bool| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => wide(rest, false),
        [0xFE, 0xFF, rest @ ..] => wide(rest, true),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) => bytes.iter().map(|&b| cp1252(b)).collect(),
        },
    }
}

fn cp1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&byte) { HIGH[byte as usize - 0x80] } else { byte as char }
}

pub fn parse(text: &str) -> Vec<Cue> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = if text.contains("[Events]") { parse_ass(&text) } else { parse_srt(&text) };
    cues.retain(|c| c.end > c.start && !c.text.is_empty());
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// `1:02:03,450`, `02:03.45`
fn time(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    for part in text.trim().replace(',', ".").split(':') {
        let value = part.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)?;
        seconds = seconds * 60.0 + value;
    }
    Some(seconds)
}

fn parse_srt(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((from, to)) = line.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (time(from), to.split_whitespace().next().and_then(time)) else { continue };
        let mut body = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() || next.contains("-->") {
                break;
            }
            body.push(strip(lines.next().unwrap(), '<', '>'));
        }
        // a missing empty line: the next cue's number is not text
        if lines.peek().is_some_and(|l| l.contains("-->")) && body.last().is_some_and(|l| l.trim().parse::<u32>().is_ok()) {
            body.pop();
        }
        let text = strip(&body.join("\n"), '{', '}').replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ");
        cues.push(Cue { start, end, text: text.trim().to_owned() });
    }
    cues
}

fn parse_ass(text: &str) -> Vec<Cue> {
    let (mut start_at, mut end_at, mut text_at) = (1, 2, 9);
    let mut events = false;
    let mut cues = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            events = line == "[Events]";
        } else if !events {
            continue;
        } else if let Some(format) = line.strip_prefix("Format:") {
            for (i, name) in format.split(',').enumerate() {
                match name.trim() {
                    "Start" => start_at = i,
                    "End" => end_at = i,
                    "Text" => text_at = i,
                    _ => {}
                }
            }
        } else if let Some(event) = line.strip_prefix("Dialogue:") {
            let fields: Vec<&str> = event.splitn(text_at + 1, ',').collect();
            let get = |i: usize| fields.get(i).copied().unwrap_or("");
            // drawings are shapes, not words
            if get(text_at).contains("\\p1") {
                continue;
            }
            if let (Some(start), Some(end)) = (time(get(start_at)), time(get(end_at))) {
                let body = strip(get(text_at), '{', '}').replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
                cues.push(Cue { start, end, text: body.trim().to_owned() });
            }
        }
    }
    cues
}

/// Drops `<i>` or `{\an8}` marks; a lone `<` stays.
fn strip(text: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(from) = rest.find(open) {
        let Some(length) = rest[from..].find(close) else { break };
        out.push_str(&rest[..from]);
        rest = &rest[from + length + close.len_utf8()..];
    }
    out.push_str(rest);
    out
}

/// The text to show at `now`: overlapping lines together, in file order.
pub fn at(cues: &[Cue], now: f64) -> String {
    let end = cues.partition_point(|c| c.start <= now);
    // shortcut: looks 50 cues back, a line that stays longer than 50 newer ones disappears early
    let shown: Vec<&str> = cues[end.saturating_sub(50)..end].iter().filter(|c| c.end > now).map(|c| c.text.as_str()).collect();
    shown.join("\n")
}

/// Subtitle files that belong to the video: same folder or `Subs`, name starting with the video's.
pub fn beside(video: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem()) else { return Vec::new() };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut found = Vec::new();
    for dir in [dir.to_path_buf(), dir.join("Subs"), dir.join("Subtitles")] {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
            let ours = name == stem || name.strip_prefix(&stem).is_some_and(|r| r.starts_with(['.', '_', '-', ' ', '[', '(']));
            if ours && crate::cone::library::is_kind(&path, &EXTENSIONS) {
                found.push(path);
            }
        }
    }
    found.sort_by_key(|p| p.as_os_str().len());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt() {
        let cues = parse("1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i>\r\nworld\r\n\r\n2\r\n01:00:00,000 --> 01:00:01,000 X1:1\r\n{\\an8}2 < 3 &amp; 4\r\n");
        assert_eq!(cues[0], Cue { start: 1.0, end: 2.5, text: "Hello\nworld".into() });
        assert_eq!(cues[1], Cue { start: 3600.0, end: 3601.0, text: "2 < 3 & 4".into() });
    }

    #[test]
    fn srt_without_empty_lines() {
        let cues = parse("1\n00:01,0 --> 00:02,0\nA\n2\n00:03,0 --> 00:04,0\nB");
        assert_eq!(cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    }

    #[test]
    fn vtt() {
        assert_eq!(parse("WEBVTT\n\n00:01.000 --> 00:02.000 align:start\n<v Bob>Hi")[0].text, "Hi");
    }

    #[test]
    fn ass() {
        let text = "[Script Info]\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.50,0:00:03.00,Default,,0,0,0,,{\\b1}One, two\\Nthree\nDialogue: 0,0:00:01.50,0:00:03.00,Default,,0,0,0,,{\\p1}m 0 0 l 5 5";
        assert_eq!(parse(text), [Cue { start: 1.5, end: 3.0, text: "One, two\nthree".into() }]);
    }

    #[test]
    fn overlapping_lines_show_together() {
        let cues = parse("0:01 --> 0:05\nA\n\n0:02 --> 0:03\nB");
        assert_eq!((at(&cues, 0.5).as_str(), at(&cues, 2.5).as_str(), at(&cues, 3.0).as_str()), ("", "A\nB", "A"));
    }

    #[test]
    fn encodings() {
        assert_eq!(decode(b"caf\xe9 \x93x\x94"), "café “x”");
        assert_eq!(decode(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode("日本".as_bytes()), "日本");
    }

    #[test]
    fn garbage_does_not_crash() {
        for text in ["", "-->", "a --> b", "[Events]\nDialogue: ,", "<", "{", "1:x --> 2"] {
            assert!(parse(text).is_empty());
        }
    }
}

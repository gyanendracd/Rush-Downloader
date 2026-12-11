//! A video's transcript: what is said in it, saved as a text file.
//!
//! The words come from the video's own subtitles where it has them, else
//! from the captions the site makes by itself. yt-dlp lists the tracks and
//! fetches the chosen one; the app turns its cues into plain paragraphs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use serde_json::Value;

use crate::media::{base_command, command, cut_short, debug, find_tool, friendly, named_base, remove_work_dir, work_dir, TRIES};
use crate::task::{Fail, Live};
use crate::{Inner, Record, Status};

/// One subtitle track of a video, by the name the site lists it under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Track {
    pub(crate) lang: String,
    /// Made by the site from the sound, not written by a person.
    pub(crate) auto: bool,
}

/// Tracks some sites list beside the subtitles that are not what is said:
/// the chat of a live broadcast, comments that fly over the picture.
const NOT_SPEECH: [&str; 4] = ["live_chat", "danmaku", "comments", "rechat"];

/// The first part of a language's name: "en" of "en-US".
fn primary(lang: &str) -> String {
    lang.split(['-', '_']).next().unwrap_or(lang).to_ascii_lowercase()
}

/// The languages one of the two lists ("subtitles", "automatic_captions")
/// has a track for.
fn languages(info: &Value, list: &str) -> Vec<String> {
    info.get(list)
        .and_then(|l| l.as_object())
        .into_iter()
        .flatten()
        .filter(|(lang, formats)| !NOT_SPEECH.contains(&lang.as_str()) && formats.as_array().is_some_and(|f| !f.is_empty()))
        .map(|(lang, _)| lang.clone())
        .collect()
}

/// The track in `wanted`'s language: named exactly so, else the shortest
/// name of that language ("en" before "en-GB").
fn in_language<'a>(tracks: &'a [String], wanted: &str) -> Option<&'a String> {
    tracks.iter().find(|t| t.eq_ignore_ascii_case(wanted)).or_else(|| {
        let wanted = primary(wanted);
        tracks.iter().filter(|t| primary(t) == wanted && !t.ends_with("-orig")).min_by_key(|t| t.len())
    })
}

/// Which track holds the video's transcript: the language the video is
/// spoken in, written by a person where there is such a track, else as the
/// site heard it. A video whose language is not told gives its English
/// track, else its first. `None`: the video has no subtitles of any kind.
pub(crate) fn pick(info: &Value) -> Option<Track> {
    let written = languages(info, "subtitles");
    let heard = languages(info, "automatic_captions");
    // Among the captions a site makes, most are translations by machine;
    // YouTube marks the one it heard: "en-orig".
    let marked = heard.iter().find(|t| t.ends_with("-orig"));
    let spoken = info
        .get("language")
        .and_then(|l| l.as_str())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .or_else(|| marked.map(|t| t.trim_end_matches("-orig").to_string()));
    let track = |lang: &String, auto: bool| Track { lang: lang.clone(), auto };
    if let Some(spoken) = &spoken {
        if let Some(lang) = in_language(&written, spoken) {
            return Some(track(lang, false));
        }
        if let Some(lang) = marked.or_else(|| in_language(&heard, spoken)) {
            return Some(track(lang, true));
        }
    }
    let usual = |tracks: &[String]| in_language(tracks, "en").or(tracks.first()).cloned();
    usual(&written).map(|lang| track(&lang, false)).or_else(|| usual(&heard).map(|lang| track(&lang, true)))
}

/// One line of a subtitle file as it is shown on screen.
struct Cue {
    start: f64,
    end: f64,
    lines: Vec<String>,
}

/// "00:01:02.500", "01:02.500" or "00:01:02,500" (as .srt writes it), in seconds.
fn seconds(text: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut parts = 0;
    for part in text.trim().split(':') {
        total = total * 60.0 + part.replace(',', ".").parse::<f64>().ok().filter(|v| *v >= 0.0)?;
        parts += 1;
    }
    (2..=3).contains(&parts).then_some(total)
}

/// A cue's line as plain words: without the marks that time each word or
/// set its look ("<00:00:01.200><c> word</c>", "<i>", "{\an8}").
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(['<', '{']) {
        out.push_str(&rest[..at]);
        let (open, close) = if rest[at..].starts_with('<') { ('<', '>') } else { ('{', '}') };
        let inside = &rest[at + 1..];
        // A mark starts with a letter, a digit, "/" or "\"; anything else
        // ("2 < 3") is the speaker's own.
        let is_mark = match (inside.find(close), inside.chars().next()) {
            (Some(_), Some(first)) if open == '<' => first.is_ascii_alphanumeric() || first == '/',
            (Some(_), Some(first)) => first == '\\',
            _ => false,
        };
        match inside.find(close) {
            Some(end) if is_mark => rest = &inside[end + 1..],
            _ => {
                out.push(open);
                rest = inside;
            }
        }
    }
    out.push_str(rest);
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lrm;", "")
        .replace("&rlm;", "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The cues of a .vtt or .srt file, in order.
fn cues(file: &str) -> Vec<Cue> {
    let mut found: Vec<Cue> = Vec::new();
    let mut open = false;
    for line in file.trim_start_matches('\u{feff}').lines() {
        // "00:00:01.200 --> 00:00:03.360 align:start": a cue starts.
        let times = line.split_once("-->").and_then(|(from, to)| Some((seconds(from)?, seconds(to.split_whitespace().next()?)?)));
        if let Some((start, end)) = times {
            found.push(Cue { start, end, lines: Vec::new() });
            open = true;
        } else if line.is_empty() {
            // An empty line ends a cue; what follows until the next cue (its
            // number, a note, a style) is not text.
            open = false;
        } else if open {
            let words = plain(line);
            if !words.is_empty() {
                found.last_mut().expect("a cue is open").lines.push(words);
            }
        }
    }
    found
}

/// Written without spaces between words (Chinese, Japanese): its lines are
/// joined as they are.
fn unspaced(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xFF00..=0xFF60)
}

fn ends_a_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', '”', '’', ')', ']', '」', '』'])
        .ends_with(['.', '!', '?', '…', '。', '！', '？'])
}

/// A pause this long, in seconds, starts a new paragraph.
const PAUSE: f64 = 2.0;
/// A paragraph ends at the first full sentence past this many bytes...
const PARAGRAPH: usize = 500;
/// ...and at this many whatever it holds (captions made by a site may have no full stops).
const PARAGRAPH_MOST: usize = 1100;

/// The words of a subtitle file (.vtt or .srt) as paragraphs of plain text.
///
/// `auto`: the captions were made by the site. Those roll: each cue shows
/// the line before it again above the new one, so a line already written
/// is not written twice.
pub(crate) fn text_of(file: &str, auto: bool) -> String {
    let rolling = auto || file.contains("<c>");
    let mut paragraphs: Vec<String> = Vec::new();
    let mut now = String::new();
    let mut shown: Vec<String> = Vec::new();
    let mut last_end: Option<f64> = None;
    for cue in cues(file) {
        let fresh: Vec<&String> = cue.lines.iter().filter(|l| !(rolling && shown.contains(l))).collect();
        if !fresh.is_empty() && !now.is_empty() && last_end.is_some_and(|end| cue.start - end >= PAUSE) {
            paragraphs.push(std::mem::take(&mut now));
        }
        for line in fresh {
            if now.len() >= PARAGRAPH_MOST || (now.len() >= PARAGRAPH && ends_a_sentence(&now)) {
                paragraphs.push(std::mem::take(&mut now));
            }
            let joined = now.chars().next_back().zip(line.chars().next()).is_some_and(|(a, b)| unspaced(a) && unspaced(b));
            if !now.is_empty() && !joined {
                now.push(' ');
            }
            now.push_str(line);
        }
        last_end = Some(last_end.map_or(cue.end, |end| end.max(cue.end)));
        if !cue.lines.is_empty() || !rolling {
            shown = cue.lines;
        }
    }
    if !now.is_empty() {
        paragraphs.push(now);
    }
    paragraphs.join("\n\n")
}

/// What yt-dlp said went wrong, from everything it printed: its last
/// error, else its last complaint about the subtitles.
fn complaint(stderr: &[u8]) -> Option<String> {
    let said = String::from_utf8_lossy(stderr);
    let lines = || said.lines().rev();
    lines()
        .find(|l| l.starts_with("ERROR:"))
        .map(friendly)
        .or_else(|| lines().find(|l| l.starts_with("WARNING:") && l.to_ascii_lowercase().contains("subtitle")).map(|l| l.trim_start_matches("WARNING:").trim().to_string()))
}

/// The same, in words for the download's row.
fn why_not(stderr: &[u8]) -> Fail {
    match complaint(stderr) {
        // The site turns away those who ask too often; later it answers again.
        Some(said) if said.contains("429") || said.to_ascii_lowercase().contains("too many requests") => {
            Fail::Fatal("The site is turning away transcript requests for now (too many were made). Wait a while and retry".into())
        }
        Some(said) if cut_short(&said) => Fail::Retry(format!("The transcript could not be fetched: {said}")),
        Some(said) => Fail::Fatal(format!("The transcript could not be fetched: {said}")),
        None => Fail::Fatal("The site gave no transcript for this video".into()),
    }
}

/// Asks yt-dlp what the page holds: everything it knows of the video (its
/// subtitle tracks among it) and the name its file would get.
async fn look_up(inner: &Arc<Inner>, live: &Arc<Live>, rec: &Record, ytdlp: &Path, work: &Path) -> Result<(String, String), Fail> {
    let mut cmd = base_command(ytdlp, inner, rec, "", work);
    cmd.args(["--print", "OMNINAME|%(filename)s", "--print", "OMNIJSON|%()j"])
        .arg("--")
        .arg(&rec.url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd.spawn().map_err(|e| Fail::Fatal(format!("could not start yt-dlp: {e}")))?;
    // Dropping the unfinished call stops yt-dlp (kill_on_drop).
    let out = tokio::select! {
        _ = live.cancel.cancelled() => return Err(Fail::Cancelled),
        o = child.wait_with_output() => o.map_err(|e| Fail::Fatal(format!("yt-dlp failed: {e}")))?,
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| l.starts_with("ERROR:"))
            .map(friendly)
            .unwrap_or_else(|| format!("yt-dlp stopped unexpectedly ({})", out.status));
        return Err(Fail::Fatal(msg));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut stem = None;
    let mut json = None;
    for line in stdout.lines() {
        if let Some(path) = line.strip_prefix("OMNINAME|") {
            stem = Path::new(path.trim()).file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty());
        } else if let Some(read) = line.strip_prefix("OMNIJSON|") {
            json = Some(read.to_string());
        }
    }
    json.zip(stem).ok_or_else(|| Fail::Fatal("no video was found on this page".into()))
}

/// Saves the transcript of the video at the download's link as a text file.
pub(crate) async fn run(inner: &Arc<Inner>, id: u64, live: &Arc<Live>, rec: &Record) -> Result<(), Fail> {
    let saved = save(inner, id, live, rec).await;
    // A transcript is small and fetched in one go: a run that stopped has
    // nothing a later one goes on from. What it read of the page and the
    // subtitles it fetched go with its private folder, however it ended.
    remove_work_dir(&rec.dir, id);
    saved
}

async fn save(inner: &Arc<Inner>, id: u64, live: &Arc<Live>, rec: &Record) -> Result<(), Fail> {
    let ytdlp = find_tool("yt-dlp").ok_or_else(|| {
        Fail::Fatal("A transcript is read from the video's page. That needs yt-dlp, which is not installed; install it under Settings, Advanced, Engines".into())
    })?;
    std::fs::create_dir_all(&rec.dir).map_err(|e| Fail::Fatal(format!("could not create folder: {e}")))?;
    inner.update(id, |r| {
        r.media = true;
        r.resumable = true;
        r.segments.clear();
    });
    // A download that was given a name keeps it (see media.rs).
    if rec.user_named {
        inner.claim_named_stem(id, &named_base(rec));
    }
    let work = work_dir(&rec.dir, id);
    std::fs::create_dir_all(&work).map_err(|e| Fail::Fatal(format!("could not create folder: {e}")))?;

    let mut tries = 0;
    let (json, stem) = loop {
        tries += 1;
        match look_up(inner, live, rec, &ytdlp, &work).await {
            Err(Fail::Fatal(e)) if tries < TRIES && cut_short(&e) => {
                debug(|| format!("the connection was cut while asking the site (try {tries}), trying again"));
                tokio::select! {
                    _ = live.cancel.cancelled() => return Err(Fail::Cancelled),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(700)) => {}
                }
            }
            other => break other?,
        }
    };
    let info: Value = serde_json::from_str(&json).map_err(|_| Fail::Fatal("no video was found on this page".into()))?;
    let Some(track) = pick(&info) else {
        return Err(Fail::Fatal("This video has no transcript: it has neither subtitles nor captions made by the site".into()));
    };
    debug(|| format!("transcript from the {} track {:?}", if track.auto { "site-made" } else { "written" }, track.lang));
    let name = format!("{stem}.txt");
    let picture = info.get("thumbnail").and_then(|t| t.as_str()).filter(|t| t.starts_with("http")).map(str::to_string);
    inner.update(id, |r| {
        r.filename = name.clone();
        r.status = Status::Downloading;
        if picture.is_some() {
            r.thumbnail = picture;
        }
    });

    // yt-dlp fetches the track from what it has just read, so the page is
    // not asked for a second time.
    let read = work.join("video.json");
    std::fs::write(&read, &json).map_err(|e| Fail::Fatal(format!("could not save the video's details: {e}")))?;
    // The track's name is matched as a pattern: its own marks are taken as written.
    let lang: String = track.lang.chars().flat_map(|c| (!c.is_ascii_alphanumeric() && c != '-' && c != '_').then_some('\\').into_iter().chain([c])).collect();
    let mut cmd = command(&ytdlp);
    cmd.args(["--encoding", "utf-8", "--no-colors", "--skip-download", "--retries", "10", "--retry-sleep", "1"])
        .arg(if track.auto { "--write-auto-subs" } else { "--write-subs" })
        .arg("--sub-langs")
        .arg(lang)
        .args(["--sub-format", "vtt/srt/best"])
        .arg("-P")
        .arg(&work)
        .args(["-o", "transcript.%(ext)s"]);
    // A track in another form is turned into one the app reads.
    if let Some(ffmpeg) = find_tool("ffmpeg") {
        cmd.args(["--convert-subs", "vtt"]).arg("--ffmpeg-location").arg(ffmpeg);
    }
    inner.add_sign_in(&mut cmd, Some(&work), &rec.proxy);
    for (k, v) in &inner.request_headers(rec) {
        cmd.arg("--add-headers").arg(format!("{k}:{v}"));
    }
    cmd.arg("--load-info-json").arg(&read).stdout(Stdio::null()).stderr(Stdio::piped());
    let child = cmd.spawn().map_err(|e| Fail::Fatal(format!("could not start yt-dlp: {e}")))?;
    let out = tokio::select! {
        _ = live.cancel.cancelled() => return Err(Fail::Cancelled),
        o = child.wait_with_output() => o.map_err(|e| Fail::Fatal(format!("yt-dlp failed: {e}")))?,
    };

    let fetched: Vec<PathBuf> = std::fs::read_dir(&work)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("transcript.")))
        // Not the text file a run before this one was writing.
        .filter(|path| path.extension().is_some_and(|e| e != "part"))
        .collect();
    let readable = |path: &&PathBuf| path.extension().is_some_and(|e| e == "vtt" || e == "srt");
    let Some(file) = fetched.iter().find(readable) else {
        return Err(match fetched.first().and_then(|p| p.extension()) {
            Some(form) => Fail::Fatal(format!(
                "This video's transcript comes in a form (.{}) that needs FFmpeg to read; install it under Settings, Advanced, Engines",
                form.to_string_lossy()
            )),
            None => why_not(&out.stderr),
        });
    };
    let subtitles = std::fs::read(file).map_err(|e| Fail::Fatal(format!("could not read the transcript: {e}")))?;
    let words = text_of(&String::from_utf8_lossy(&subtitles), track.auto);
    if words.is_empty() {
        return Err(Fail::Fatal("This video's transcript is empty".into()));
    }

    // The file opens with what it is the transcript of.
    let title = info.get("title").and_then(|t| t.as_str()).map(str::trim).filter(|t| !t.is_empty());
    let page = info.get("webpage_url").and_then(|u| u.as_str()).filter(|u| u.starts_with("http")).unwrap_or(&rec.url);
    let text = match title {
        Some(title) => format!("{title}\n{page}\n\n{words}\n"),
        None => format!("{page}\n\n{words}\n"),
    };
    let part = work.join("transcript.txt.part");
    std::fs::write(&part, &text).map_err(|e| Fail::Fatal(format!("could not save the transcript: {e}")))?;
    let mut final_name = None;
    for n in 0..10_000 {
        let candidate = crate::probe::candidate(&name, n);
        let dest = rec.dir.join(&candidate);
        if dest.exists() {
            continue;
        }
        std::fs::rename(&part, &dest).map_err(|e| Fail::Fatal(format!("could not move finished file: {e}")))?;
        final_name = Some(candidate);
        break;
    }
    let final_name = final_name.ok_or_else(|| Fail::Fatal("could not find a free file name".into()))?;
    let size = text.len() as u64;
    live.downloaded.store(size, Relaxed);
    live.total_hint.store(size, Relaxed);
    inner.update(id, |r| {
        r.filename = final_name.clone();
        r.total = Some(size);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track(lang: &str, auto: bool) -> Option<Track> {
        Some(Track { lang: lang.into(), auto })
    }

    #[test]
    fn the_track_in_the_spoken_language_is_the_transcript() {
        let one = json!([{ "ext": "vtt", "url": "https://s.test/a.vtt" }]);
        // Written by a person, in the language the video is spoken in.
        let both = json!({
            "language": "en-US",
            "subtitles": { "de": one, "en": one, "en-GB": one, "live_chat": one },
            "automatic_captions": { "en": one, "en-orig": one, "fr": one },
        });
        assert_eq!(pick(&both), track("en", false));
        // Written only in other languages: what the site heard is what was said.
        let translated = json!({
            "language": "hi",
            "subtitles": { "en": one },
            "automatic_captions": { "en": one, "hi": one },
        });
        assert_eq!(pick(&translated), track("hi", true));
        // The language is not told, but YouTube marks the track it heard.
        let marked = json!({ "automatic_captions": { "en": one, "es": one, "es-orig": one } });
        assert_eq!(pick(&marked), track("es-orig", true));
        // Nothing says which language: English, else the first.
        let untold = json!({ "language": null, "subtitles": { "de": one, "en": one } });
        assert_eq!(pick(&untold), track("en", false));
        assert_eq!(pick(&json!({ "subtitles": { "pt-BR": one } })), track("pt-BR", false));
        // A broadcast's chat is not a transcript, and neither is an empty list.
        assert_eq!(pick(&json!({ "subtitles": { "live_chat": one }, "automatic_captions": { "en": [] } })), None);
        assert_eq!(pick(&json!({ "title": "A clip" })), None);
    }

    #[test]
    fn written_subtitles_become_paragraphs() {
        let file = "\u{feff}WEBVTT\nKind: captions\nLanguage: en\n\nNOTE made by hand\n\n\
            1\n00:00:01.200 --> 00:00:03.360\nAll right, so here we are, in front of the\nelephants.\n\n\
            00:00:03.400 --> 00:00:05.000 line:10%\n<i>They</i> have really &amp; truly <b>long</b> trunks, 2 < 3.\n\n\
            00:00:09.000 --> 00:00:10.000\n- No.\n\n00:00:10.000 --> 00:00:11.000\n- No.\n";
        assert_eq!(
            text_of(file, false),
            "All right, so here we are, in front of the elephants. They have really & truly long trunks, 2 < 3.\n\n- No. - No."
        );
    }

    #[test]
    fn an_srt_file_reads_the_same() {
        let file = "1\r\n00:00:01,000 --> 00:00:02,000\r\n{\\an8}Hello there.\r\n\r\n2\r\n00:00:02,100 --> 00:00:03,000\r\n<font color=\"#fff\">General</font> Kenobi.\r\n";
        assert_eq!(text_of(file, false), "Hello there. General Kenobi.");
    }

    #[test]
    fn rolling_captions_are_written_once() {
        // As YouTube makes them: every line is shown again above the next.
        let file = "WEBVTT\n\n\
            00:00:04.280 --> 00:00:06.830 align:start position:0%\n \nThis<00:00:04.760><c> is</c><00:00:04.960><c> a</c><00:00:05.000><c> three.</c>\n\n\
            00:00:06.830 --> 00:00:06.840 align:start position:0%\nThis is a three.\n \n\n\
            00:00:06.840 --> 00:00:08.350 align:start position:0%\nThis is a three.\nand<00:00:07.040><c> rendered</c><00:00:07.360><c> low</c>\n\n\
            00:00:08.350 --> 00:00:08.360 align:start position:0%\nand rendered low\n \n\n\
            00:00:08.360 --> 00:00:11.230 align:start position:0%\nand rendered low\nresolution\n";
        assert_eq!(text_of(file, true), "This is a three. and rendered low resolution");
    }

    #[test]
    fn long_speech_is_broken_into_paragraphs() {
        // With full stops: at the first sentence past the usual length.
        let mut file = String::from("WEBVTT\n\n");
        for i in 0..60 {
            file.push_str(&format!("00:00:{i:02}.000 --> 00:00:{i:02}.900\nThis is sentence number {i} of the talk.\n\n"));
        }
        let text = text_of(&file, false);
        let paragraphs: Vec<&str> = text.split("\n\n").collect();
        assert!(paragraphs.len() > 2, "{text}");
        assert!(paragraphs.iter().all(|p| p.ends_with('.') && p.len() < PARAGRAPH + 60), "{text}");
        // Without any: at the most a paragraph holds.
        let unbroken = file.replace(" of the talk.", " and");
        assert!(text_of(&unbroken, false).split("\n\n").all(|p| p.len() <= PARAGRAPH_MOST + 40));
        // Lines of a language written without spaces are joined as they are.
        let chinese = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\n你好\n世界\n\n00:00:02.000 --> 00:00:03.000\nhello\n";
        assert_eq!(text_of(chinese, false), "你好世界 hello");
    }

    #[test]
    fn times_are_read_in_every_form() {
        assert_eq!(seconds("00:01:02.500"), Some(62.5));
        assert_eq!(seconds(" 01:02,500 "), Some(62.5));
        assert_eq!(seconds("1:00:00.000"), Some(3600.0));
        assert_eq!(seconds("soon"), None);
        assert_eq!(seconds("12"), None);
    }

    #[test]
    fn a_refusal_is_told_apart_from_no_transcript() {
        let refused = b"WARNING: [youtube] abc: Some formats are missing\nWARNING: Unable to download video subtitles for 'en': HTTP Error 429: Too Many Requests\n";
        assert!(matches!(why_not(refused), Fail::Fatal(e) if e.contains("too many")));
        assert!(matches!(why_not(b""), Fail::Fatal(e) if e.contains("no transcript")));
        assert!(matches!(why_not(b"ERROR: Unable to download webpage: timed out"), Fail::Retry(_)));
    }
}

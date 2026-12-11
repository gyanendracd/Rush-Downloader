//! A part of a video, cut out of it: only that part is downloaded.
//!
//! The editor plays the video while the part is chosen. Nothing is saved
//! for that: a small stream of the video is read from its site a piece at a
//! time, as the player asks for it. The download itself is yt-dlp's, given
//! the two moments (media.rs).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::media::MediaInfo;
use crate::Inner;

/// The part of a video to save, from one moment to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip {
    /// Where it starts and ends, in thousandths of a second from the video's start.
    pub start_ms: u64,
    pub end_ms: u64,
    /// Cut exactly at those moments, which means encoding the clip anew.
    /// Without it the clip starts at the key frame before its start: quicker,
    /// and up to a few seconds early.
    #[serde(default)]
    pub exact: bool,
}

/// "42", "42.5": seconds as yt-dlp reads them.
fn seconds(ms: u64) -> String {
    if ms % 1000 == 0 {
        (ms / 1000).to_string()
    } else {
        format!("{}.{:03}", ms / 1000, ms % 1000).trim_end_matches('0').to_string()
    }
}

/// "42s", "1m05s", "1h02m03.5s": a moment as it reads in a file's name.
fn moment(ms: u64) -> String {
    let (h, m) = (ms / 3_600_000, ms / 60_000 % 60);
    let s = seconds(ms % 60_000);
    // "5" → "05" after minutes, "5.5" → "05.5".
    let padded = if s.split('.').next().is_some_and(|whole| whole.len() < 2) { format!("0{s}") } else { s.clone() };
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, m) => format!("{m}m{padded}s"),
        (h, m) => format!("{h}h{m:02}m{padded}s"),
    }
}

impl Clip {
    /// Why this part cannot be cut, if it cannot.
    pub(crate) fn problem(&self) -> Option<&'static str> {
        (self.end_ms <= self.start_ms).then_some("A clip has to end after it starts")
    }

    /// The part as yt-dlp is told it: "*42-72.5".
    pub(crate) fn section(&self) -> String {
        format!("*{}-{}", seconds(self.start_ms), seconds(self.end_ms))
    }

    /// The part as the file's name tells it: "clip 42s-1m12.5s".
    pub(crate) fn tag(&self) -> String {
        format!("clip {}-{}", moment(self.start_ms), moment(self.end_ms))
    }
}

/// A video page as the editor opens it.
#[derive(Clone, Debug, Serialize)]
pub struct ClipSource {
    pub info: MediaInfo,
    /// The stream to play while choosing, by the name it is asked for
    /// with; `None` where the site serves nothing a player here can play.
    pub video: Option<String>,
    /// Its sound, where the picture's stream carries none.
    pub audio: Option<String>,
}

/// A piece of a stream being played.
#[derive(Clone, Debug)]
pub struct PreviewChunk {
    /// The first byte's place in the stream.
    pub start: u64,
    /// The whole stream's size, where its server tells.
    pub total: Option<u64>,
    /// "video/mp4", "audio/mp4"...
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

/// One stream the editor may ask pieces of.
struct Playing {
    token: String,
    origin: Origin,
    content_type: &'static str,
    total: Option<u64>,
}

/// Where a stream's bytes come from.
enum Origin {
    /// A site, read a piece at a time as the player asks.
    Web { url: String, headers: Vec<(String, String)> },
    /// A file on this computer the user added to a project (edit.rs).
    File(std::path::PathBuf),
}

/// The streams of the videos opened last. The few before them are kept, as
/// a player may still be asking for theirs.
fn playing() -> &'static Mutex<VecDeque<Playing>> {
    static PLAYING: OnceLock<Mutex<VecDeque<Playing>>> = OnceLock::new();
    PLAYING.get_or_init(Default::default)
}

/// A project can hold many files and pictures, each with a stream of its own.
const KEPT: usize = 64;
/// The most one answer holds: a player asks "from here on" and is given
/// this much, then asks again.
const PIECE: u64 = 1024 * 1024;

pub(crate) fn token() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).expect("the system's random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn text<'a>(format: &'a Value, key: &str) -> Option<&'a str> {
    format.get(key).and_then(|v| v.as_str()).filter(|v| !v.is_empty())
}

/// Has a picture: its coding is named, or not told (a plain file is taken to have one).
fn pictured(format: &Value) -> bool {
    text(format, "vcodec") != Some("none")
}

/// Sound alone: said to have no picture, and not said to have no sound.
fn sound_alone(format: &Value) -> bool {
    text(format, "vcodec") == Some("none") && text(format, "acodec") != Some("none")
}

/// A plain link to one file, which can be read from any byte on.
fn plain_file(format: &Value) -> bool {
    matches!(text(format, "protocol"), Some("https" | "http")) && text(format, "url").is_some_and(|u| u.starts_with("http"))
}

/// What a player is told a stream is, by the kind of file it comes in.
fn content_type(format: &Value, picture: bool) -> Option<&'static str> {
    Some(match (text(format, "ext")?, picture) {
        ("mp4" | "m4v" | "mov", true) => "video/mp4",
        ("webm", true) => "video/webm",
        ("m4a" | "mp4", false) => "audio/mp4",
        ("webm" | "weba", false) => "audio/webm",
        ("mp3", false) => "audio/mpeg",
        ("ogg" | "opus", false) => "audio/ogg",
        _ => return None,
    })
}

/// How widely a picture's coding plays: H.264 everywhere, the others in most players.
fn plays_widely(format: &Value) -> u8 {
    match text(format, "vcodec").unwrap_or("") {
        c if c.starts_with("avc") || c.starts_with("h264") => 3,
        c if c.starts_with("vp") => 2,
        c if c.starts_with("av01") => 1,
        // Not told: a plain .mp4 is nearly always H.264.
        _ => 2,
    }
}

/// The largest picture worth playing in the editor's small player.
const PLAYER_HEIGHT: u64 = 480;

/// The streams to play in the editor: a small picture, and its sound where
/// the picture's stream has none. Both are plain files a player can read
/// from any moment; a video served only in pieces (HLS) gives neither.
fn streams(info: &Value) -> (Option<&Value>, Option<&Value>) {
    let formats: Vec<&Value> = match info.get("formats").and_then(|f| f.as_array()) {
        Some(formats) if !formats.is_empty() => formats.iter().collect(),
        _ => vec![info],
    };
    let height = |f: &Value| f.get("height").and_then(|h| h.as_u64()).unwrap_or(0);
    let picture = formats
        .iter()
        .copied()
        .filter(|f| plain_file(f) && pictured(f) && content_type(f, true).is_some())
        // A stream said to have no sound is known to; one that does not say has it.
        .max_by_key(|f| {
            let fits = height(f) <= PLAYER_HEIGHT;
            (
                // one file with picture and sound together, if it is not tiny
                text(f, "acodec") != Some("none") && height(f) >= 240 || !formats.iter().any(|a| plain_file(a) && sound_alone(a)),
                fits,
                plays_widely(f),
                // the largest that fits, else the smallest of the larger ones
                if fits { height(f) as i64 } else { -(height(f) as i64) },
            )
        });
    let Some(picture) = picture else { return (None, None) };
    if text(picture, "acodec") != Some("none") {
        return (Some(picture), None);
    }
    let rate = |f: &Value| f.get("abr").and_then(|r| r.as_f64()).unwrap_or(0.0) as i64;
    let sound = formats
        .iter()
        .copied()
        .filter(|f| plain_file(f) && sound_alone(f) && content_type(f, false).is_some())
        .max_by_key(|f| {
            (
                // the language the video is spoken in, not a dubbed one
                f.get("language_preference").and_then(|p| p.as_i64()).unwrap_or(-1),
                text(f, "ext") == Some("m4a"),
                // good enough to hear where to cut, and no more
                if rate(f) <= 140 { rate(f) } else { -rate(f) },
            )
        });
    (Some(picture), sound)
}

/// Makes a stream one the editor can ask pieces of; gives the name to ask with.
fn offer(format: &Value, picture: bool) -> Option<String> {
    let headers = format
        .get("http_headers")
        .and_then(|h| h.as_object())
        .map(|h| h.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let one = Playing {
        token: token(),
        origin: Origin::Web { url: text(format, "url")?.to_string(), headers },
        content_type: content_type(format, picture)?,
        total: format.get("filesize").and_then(|s| s.as_u64()).filter(|s| *s > 0),
    };
    Some(keep(one))
}

fn keep(one: Playing) -> String {
    let token = one.token.clone();
    let mut kept = playing().lock().unwrap();
    kept.push_back(one);
    while kept.len() > KEPT {
        kept.pop_front();
    }
    token
}

/// What a player is told a file on this computer is, by its extension.
fn file_type(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp4" | "m4v" | "mov" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "ogv" => "video/ogg",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "weba" => "audio/webm",
        _ => return None,
    })
}

/// Makes a file the user added to a project one the editor's player can
/// read; gives the name to ask with, or `None` for a kind of file a player
/// here cannot show (it is still rendered, by FFmpeg).
pub(crate) fn offer_file(path: &std::path::Path) -> Option<String> {
    let content_type = file_type(path)?;
    let total = std::fs::metadata(path).ok().filter(|m| m.is_file())?.len();
    Some(keep(Playing { token: token(), origin: Origin::File(path.to_path_buf()), content_type, total: Some(total) }))
}

/// Reads a piece of a file on this computer.
async fn file_chunk(path: &std::path::Path, start: u64, last: u64, content_type: &'static str, total: u64) -> Result<PreviewChunk, String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(path).await.map_err(|e| format!("the file could not be read: {e}"))?;
    file.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| format!("the file could not be read: {e}"))?;
    let mut bytes = vec![0u8; (last - start + 1) as usize];
    let mut filled = 0;
    while filled < bytes.len() {
        match file.read(&mut bytes[filled..]).await {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) => return Err(format!("the file could not be read: {e}")),
        }
    }
    bytes.truncate(filled);
    Ok(PreviewChunk { start, total: Some(total), content_type, bytes })
}

/// Looks a video page up for the editor.
pub(crate) async fn source(inner: &Arc<Inner>, url: &str) -> Result<ClipSource, String> {
    // Home has usually just looked the video up: that answer serves again.
    let answer = match crate::media::kept_answer(url) {
        Some(kept) => kept,
        None => crate::media::ytdlp_answer(inner, url).await?,
    };
    let info = crate::media::read_info(&answer).ok_or("no video was found on this page")?;
    if answer.get("is_live").and_then(|l| l.as_bool()) == Some(true) {
        return Err("This is a live broadcast that is still going out, so it has no part to cut yet".into());
    }
    if info.duration.unwrap_or(0) == 0 {
        return Err("The site does not say how long this video is, so a part of it cannot be chosen".into());
    }
    let (picture, sound) = streams(&answer);
    Ok(ClipSource {
        info,
        video: picture.and_then(|f| offer(f, true)),
        audio: sound.and_then(|f| offer(f, false)),
    })
}

/// "bytes 0-1023/4096": where a piece sits, and the whole's size.
fn whole_size(range: Option<&str>) -> Option<u64> {
    range?.rsplit('/').next()?.trim().parse().ok()
}

/// Reads a piece of a stream from its site, or from the user's file.
pub(crate) async fn chunk(inner: &Arc<Inner>, token: &str, start: u64, end: Option<u64>) -> Result<PreviewChunk, String> {
    let (from, content_type, total) = {
        let kept = playing().lock().unwrap();
        let one = kept.iter().find(|p| p.token == token).ok_or("This video is no longer open in the editor")?;
        let from = match &one.origin {
            Origin::Web { url, headers } => Ok((url.clone(), headers.clone())),
            Origin::File(path) => Err(path.clone()),
        };
        (from, one.content_type, one.total)
    };
    if total.is_some_and(|total| start >= total) {
        return Err("past the end of the stream".into());
    }
    let mut last = end.map_or(start + PIECE - 1, |end| end.min(start + PIECE - 1));
    // A picture is asked for whole, not a piece at a time as a player asks:
    // it is given whole.
    if content_type.starts_with("image/") && end.is_none() && start == 0 {
        last = total.map_or(last, |total| total.saturating_sub(1).min(64 * PIECE));
    }
    if let Some(total) = total {
        last = last.min(total - 1);
    }
    let (url, headers) = match from {
        Ok(web) => web,
        Err(path) => return file_chunk(&path, start, last, content_type, total.unwrap_or(0)).await,
    };
    let client = inner.client()?;
    let mut tries = 0;
    let answer = loop {
        tries += 1;
        let asked = crate::probe::request(&client, &url, &headers)
            .header(reqwest::header::RANGE, format!("bytes={start}-{last}"))
            .timeout(Duration::from_secs(30))
            .send()
            .await;
        match asked {
            // A freshly issued link is turned away for its first seconds (YouTube).
            Ok(answer) if answer.status() == reqwest::StatusCode::FORBIDDEN && tries < 8 => {}
            Ok(answer) if answer.status().is_success() => break answer,
            Ok(answer) => return Err(format!("the site answered {}", answer.status())),
            Err(_) if tries < 3 => {}
            Err(e) => return Err(format!("the stream could not be read: {e}")),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let ranged = answer.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    if !ranged && start > 0 {
        return Err("the site does not serve this stream from the middle".into());
    }
    let told = if ranged {
        whole_size(answer.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()))
    } else {
        answer.content_length()
    };
    // A server that takes no ranges sends the whole file: only the piece
    // asked for is read from it.
    let wanted = (last - start + 1) as usize;
    let mut bytes = Vec::with_capacity(wanted);
    let mut answer = answer;
    while bytes.len() < wanted {
        match answer.chunk().await {
            Ok(Some(more)) => bytes.extend_from_slice(&more),
            Ok(None) => break,
            Err(e) if bytes.is_empty() => return Err(format!("the stream could not be read: {e}")),
            Err(_) => break,
        }
    }
    bytes.truncate(wanted);
    let total = total.or(told);
    if let Some(told) = total {
        if let Some(one) = playing().lock().unwrap().iter_mut().find(|p| p.token == token) {
            one.total = Some(told);
        }
    }
    Ok(PreviewChunk { start, total, content_type, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_part_is_told_to_ytdlp_and_named_in_the_file() {
        let clip = Clip { start_ms: 42_000, end_ms: 72_500, exact: true };
        assert_eq!(clip.section(), "*42-72.5");
        assert_eq!(clip.tag(), "clip 42s-1m12.5s");
        let long = Clip { start_ms: 3_723_000, end_ms: 3_905_250, exact: false };
        assert_eq!(long.section(), "*3723-3905.25");
        assert_eq!(long.tag(), "clip 1h02m03s-1h05m05.25s");
        assert_eq!(Clip { start_ms: 0, end_ms: 60_000, exact: false }.tag(), "clip 0s-1m00s");
        assert!(clip.problem().is_none());
        assert!(Clip { start_ms: 5_000, end_ms: 5_000, exact: false }.problem().is_some());
        // As the interface sends it; "exact" may be left out.
        let read: Clip = serde_json::from_value(json!({ "start_ms": 1500, "end_ms": 9000 })).unwrap();
        assert_eq!(read, Clip { start_ms: 1500, end_ms: 9000, exact: false });
    }

    fn id(format: Option<&Value>) -> Option<&str> {
        format.and_then(|f| f.get("format_id")?.as_str())
    }

    #[test]
    fn a_small_stream_is_played_with_its_sound() {
        // As YouTube serves it: pictures and sounds apart, and the same again in pieces.
        let apart = json!({ "formats": [
            { "format_id": "sb0", "ext": "mhtml", "protocol": "mhtml", "vcodec": "none", "acodec": "none", "url": "https://v.test/sb" },
            { "format_id": "230", "ext": "mp4", "protocol": "m3u8_native", "vcodec": "avc1.4D401E", "acodec": "none", "height": 360, "url": "https://v.test/230.m3u8" },
            { "format_id": "139-0", "ext": "m4a", "protocol": "https", "vcodec": "none", "acodec": "mp4a.40.5", "abr": 48.0, "language_preference": -1, "url": "https://v.test/139-0" },
            { "format_id": "140-0", "ext": "m4a", "protocol": "https", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.0, "language_preference": -1, "url": "https://v.test/140-0" },
            { "format_id": "140-8", "ext": "m4a", "protocol": "https", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.0, "language_preference": 10, "url": "https://v.test/140-8" },
            { "format_id": "251-8", "ext": "webm", "protocol": "https", "vcodec": "none", "acodec": "opus", "abr": 135.0, "language_preference": 10, "url": "https://v.test/251-8" },
            { "format_id": "134", "ext": "mp4", "protocol": "https", "vcodec": "avc1.4D401E", "acodec": "none", "height": 360, "url": "https://v.test/134" },
            { "format_id": "135", "ext": "mp4", "protocol": "https", "vcodec": "avc1.4D401F", "acodec": "none", "height": 480, "url": "https://v.test/135" },
            { "format_id": "244", "ext": "webm", "protocol": "https", "vcodec": "vp9", "acodec": "none", "height": 480, "url": "https://v.test/244" },
            { "format_id": "299", "ext": "mp4", "protocol": "https", "vcodec": "avc1.64002A", "acodec": "none", "height": 1080, "url": "https://v.test/299" },
        ]});
        let (picture, sound) = streams(&apart);
        assert_eq!((id(picture), id(sound)), (Some("135"), Some("140-8")));

        // One file with both in it is played alone.
        let together = json!({ "formats": [
            { "format_id": "hls-720", "ext": "mp4", "protocol": "m3u8_native", "vcodec": "avc1", "acodec": "mp4a", "height": 720, "url": "https://v.test/a.m3u8" },
            { "format_id": "http-1080", "ext": "mp4", "protocol": "https", "vcodec": "avc1", "acodec": "mp4a", "height": 1080, "url": "https://v.test/1080.mp4" },
            { "format_id": "http-360", "ext": "mp4", "protocol": "https", "height": 360, "url": "https://v.test/360.mp4" },
        ]});
        let (picture, sound) = streams(&together);
        assert_eq!((id(picture), id(sound)), (Some("http-360"), None));

        // A page that is one file.
        let single = json!({ "format_id": "0", "ext": "mp4", "protocol": "https", "url": "https://v.test/clip.mp4" });
        assert_eq!(id(streams(&single).0), Some("0"));

        // Served only in pieces: nothing a player here can play.
        let pieces = json!({ "formats": [
            { "format_id": "hls", "ext": "mp4", "protocol": "m3u8_native", "vcodec": "avc1", "acodec": "mp4a", "height": 720, "url": "https://v.test/a.m3u8" },
        ]});
        assert_eq!(streams(&pieces), (None, None));
    }

    #[test]
    fn the_whole_size_is_read_from_a_piece() {
        assert_eq!(whole_size(Some("bytes 0-1023/4096")), Some(4096));
        assert_eq!(whole_size(Some("bytes 0-1023/*")), None);
        assert_eq!(whole_size(None), None);
    }
}

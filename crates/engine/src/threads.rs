//! Threads, as any visitor sees it: a profile's newest posts, or one post,
//! from the link alone.
//!
//! Neither of the site programs reads Threads (yt-dlp and gallery-dl both
//! answer "Unsupported URL"), so the app reads it itself. It needs nothing
//! but the page: Threads writes what a page shows into the page, as data
//! for the posts a visitor sees, and that data names each post's photos and
//! videos. No account, no sign-in and no cookie is involved.
//!
//! A profile's page carries its newest few posts for a visitor who is not
//! signed in; what lies past them Threads loads as the visitor scrolls, and
//! the app does not go after it. A private profile's page carries none.

use std::sync::Arc;

use crate::media::MediaInfo;
use crate::postfiles::{picture_ext, PostFile};
use crate::profile::BROWSER_AGENT;
use crate::task::{Fail, Live};
use crate::{Inner, Record, Status};

/// What the user is told, in each case.
pub(crate) const NOT_FOUND: &str = "This Threads link was not found. Check it, or the post or profile may have been removed.";
pub(crate) const NOTHING_SHOWN: &str =
    "Threads shows none of this profile's posts to a visitor who is not signed in. That is how a private profile looks, and one with no posts.";
pub(crate) const NO_MEDIA: &str = "This Threads post has no photo or video to download.";
pub(crate) const NO_VIDEO: &str = "This Threads post has no video, so there is no sound to save.";

pub(crate) const SITE: &str = "https://www.threads.com/";

fn host_is_threads(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    ["threads.com", "threads.net"].iter().any(|site| host == *site || host == format!("www.{site}"))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 30 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

fn valid_code(code: &str) -> bool {
    (5..=40).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The page of a Threads profile, by its name.
pub(crate) fn profile_link(username: &str) -> Option<String> {
    let name = username.trim().trim_start_matches('@');
    valid_name(name).then(|| format!("{SITE}@{name}"))
}

/// The name in a link to a Threads profile ("/@someone"), or `None` for any
/// other link.
pub(crate) fn profile_of(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok().filter(|u| host_is_threads(u) && matches!(u.scheme(), "http" | "https"))?;
    let parts: Vec<&str> = parsed.path().split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [name] => name.strip_prefix('@').filter(|n| valid_name(n)).map(str::to_string),
        _ => None,
    }
}

/// The post a link points at ("/@someone/post/CODE", or "/t/CODE"): whose
/// it is, where the link says, and its code.
pub(crate) fn post_of(url: &str) -> Option<(Option<String>, String)> {
    let parsed = reqwest::Url::parse(url.trim()).ok().filter(|u| host_is_threads(u) && matches!(u.scheme(), "http" | "https"))?;
    let parts: Vec<&str> = parsed.path().split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [name, "post", code, ..] if valid_code(code) => {
            let name = name.strip_prefix('@').filter(|n| valid_name(n))?;
            Some((Some(name.to_string()), code.to_string()))
        }
        ["t", code, ..] if valid_code(code) => Some((None, code.to_string())),
        _ => None,
    }
}

/// Whether a link is one Threads post (not a profile).
pub(crate) fn is_post(url: &str) -> bool {
    post_of(url).is_some()
}

/* ---------- what a page holds ---------- */

/// One photo or video of a post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub url: String,
    pub video: bool,
    /// The picture shown for it: the photo itself, or a video's cover.
    pub picture: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Post {
    pub code: String,
    pub username: String,
    pub full_name: Option<String>,
    pub text: Option<String>,
    pub likes: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub pieces: Vec<Piece>,
}

/// What a profile's page shows a visitor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Page {
    pub posts: Vec<Post>,
    /// The profile has more posts than its page carries.
    pub more: bool,
}

fn https(value: Option<&serde_json::Value>) -> Option<String> {
    value?.as_str().filter(|a| a.starts_with("https://")).map(str::to_string)
}

/// The largest of the sizes a photo is kept in.
fn largest(node: &serde_json::Value) -> Option<String> {
    let area = |c: &serde_json::Value| c.get("width").and_then(|w| w.as_u64()).unwrap_or(0) * c.get("height").and_then(|h| h.as_u64()).unwrap_or(0);
    node.get("image_versions2")?
        .get("candidates")?
        .as_array()?
        .iter()
        .filter(|c| https(c.get("url")).is_some())
        .enumerate()
        .max_by_key(|(place, c)| (area(c), std::cmp::Reverse(*place)))
        .and_then(|(_, c)| https(c.get("url")))
}

fn piece_in(node: &serde_json::Value) -> Option<Piece> {
    let picture = largest(node);
    let video = node.get("video_versions").and_then(|v| v.as_array()).and_then(|v| v.iter().find_map(|one| https(one.get("url"))));
    match (video, picture) {
        (Some(url), picture) => Some(Piece { url, video: true, picture }),
        (None, Some(url)) => Some(Piece { url: url.clone(), video: false, picture: Some(url) }),
        (None, None) => None,
    }
}

/// A post, where `node` is one: Threads writes a post as its code, whose it
/// is, and what it holds.
fn post_in(node: &serde_json::Value) -> Option<Post> {
    let text = |from: Option<&serde_json::Value>, key: &str| from?.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let code = text(Some(node), "code").filter(|c| valid_code(c))?;
    let user = node.get("user")?;
    let username = text(Some(user), "username").filter(|n| valid_name(n))?;
    if node.get("image_versions2").is_none() && node.get("video_versions").is_none() && node.get("carousel_media").is_none() {
        return None;
    }
    let pieces: Vec<Piece> = match node.get("carousel_media").and_then(|c| c.as_array()) {
        Some(several) if !several.is_empty() => several.iter().filter_map(piece_in).collect(),
        _ => piece_in(node).into_iter().collect(),
    };
    let side = |key: &str| node.get(key).and_then(|v| v.as_u64()).filter(|n| *n > 0).map(|n| n as u32);
    Some(Post {
        code,
        username,
        full_name: text(Some(user), "full_name"),
        text: text(node.get("caption"), "text"),
        likes: node.get("like_count").and_then(|v| v.as_u64()),
        width: side("original_width"),
        height: side("original_height"),
        pieces,
    })
}

fn posts_in(value: &serde_json::Value, found: &mut Vec<Post>, more: &mut bool) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(post) = post_in(value) {
                if !found.iter().any(|p| p.code == post.code) {
                    found.push(post);
                }
                // what a post quotes or answers is another post, and not this one's
                return;
            }
            if map.get("has_next_page").and_then(|m| m.as_bool()) == Some(true) {
                *more = true;
            }
            map.values().for_each(|v| posts_in(v, found, more));
        }
        serde_json::Value::Array(list) => list.iter().for_each(|v| posts_in(v, found, more)),
        _ => {}
    }
}

/// Reads every post out of a Threads page: Threads writes them into the
/// page itself, as data for what a visitor sees there.
pub(crate) fn read_page(html: &str) -> Page {
    let mut page = Page::default();
    let mut rest = html;
    while let Some(open) = rest.find("<script") {
        rest = &rest[open..];
        let Some(start) = rest.find('>').map(|gt| gt + 1) else { break };
        let Some(end) = rest[start..].find("</script>").map(|lt| start + lt) else { break };
        let (tag, body) = (&rest[..start], &rest[start..end]);
        if tag.contains("application/json") && (body.contains("\"image_versions2\"") || body.contains("\"video_versions\"")) {
            if let Ok(data) = serde_json::from_str::<serde_json::Value>(body) {
                posts_in(&data, &mut page.posts, &mut page.more);
            }
        }
        rest = &rest[end..];
    }
    page
}

async fn page_at(client: &reqwest::Client, link: &str) -> Result<String, String> {
    let answer = client
        .get(link)
        .header(reqwest::header::USER_AGENT, BROWSER_AGENT)
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header("Sec-Fetch-Dest", "document")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Sec-Fetch-Site", "none")
        .send()
        .await
        .map_err(|e| format!("Threads could not be reached: {e}"))?;
    match answer.status().as_u16() {
        404 => return Err(NOT_FOUND.into()),
        429 => return Err("Threads is limiting requests right now. Wait a while and retry".into()),
        code if !answer.status().is_success() => return Err(format!("Threads answered {code} for this link")),
        _ => {}
    }
    answer.text().await.map_err(|e| format!("Threads's page could not be read: {e}"))
}

/// A profile's page as any visitor gets it: the posts it carries that are
/// the profile's own and hold a photo or a video.
pub(crate) async fn profile(client: &reqwest::Client, username: &str) -> Result<Page, String> {
    let link = profile_link(username).ok_or(NOT_FOUND)?;
    let mut page = read_page(&page_at(client, &link).await?);
    page.posts.retain(|post| post.username.eq_ignore_ascii_case(username.trim_start_matches('@')) && !post.pieces.is_empty());
    if page.posts.is_empty() {
        return Err(NOTHING_SHOWN.into());
    }
    Ok(page)
}

/// One post as any visitor gets it. (Its page also carries other people's
/// posts, shown under it; only the one the link names is taken.)
pub(crate) async fn post(client: &reqwest::Client, url: &str) -> Result<Post, String> {
    let (_, code) = post_of(url).ok_or(NOT_FOUND)?;
    let page = read_page(&page_at(client, url.trim()).await?);
    let found = page.posts.into_iter().find(|post| post.code == code).ok_or(NOT_FOUND)?;
    if found.pieces.is_empty() {
        return Err(NO_MEDIA.into());
    }
    Ok(found)
}

impl Post {
    fn kind(&self) -> &'static str {
        match self.pieces.as_slice() {
            [one] if one.video => "Video",
            [_] => "Photo",
            _ => "Post",
        }
    }

    /// What is shown about the post before it is downloaded.
    pub(crate) fn details(&self) -> MediaInfo {
        MediaInfo {
            title: format!("{} by @{}", self.kind(), self.username),
            thumbnail: self.pieces.first().and_then(|p| p.picture.clone()),
            duration: None,
            heights: Vec::new(),
            site: Some("Threads".into()),
            width: self.width,
            height: self.height,
            uploader: self.full_name.clone().or_else(|| Some(self.username.clone())),
            uploader_url: profile_link(&self.username),
            caption: self.text.clone(),
            likes: self.likes,
            comments: None,
            views: None,
            transcript: false,
        }
    }

    /// The post's photos and videos, as the files they become (postfiles.rs).
    pub(crate) fn files(&self) -> Vec<PostFile> {
        self.pieces.iter().map(|piece| PostFile::whole(&piece.url, if piece.video { "mp4" } else { picture_ext(&piece.url) })).collect()
    }
}

/// A post's picture, whose it is and what it says, before downloading.
pub(crate) async fn info(inner: &Arc<Inner>, url: &str) -> Result<MediaInfo, String> {
    let client = inner.client()?;
    Ok(post(&client, url).await?.details())
}

/// Downloads one post: a photo or a video as one file, several as a folder
/// named after the post; or the sound of its first video.
pub(crate) async fn run(inner: &Arc<Inner>, id: u64, live: &Arc<Live>, rec: &Record) -> Result<(), Fail> {
    let client = live.client();
    let read = tokio::select! {
        _ = live.cancel.cancelled() => return Err(Fail::Cancelled),
        p = post(&client, &rec.url) => p,
    };
    // Threads's own answers are final; a failure on the way to it is worth another try.
    let found = read.map_err(|why| if [NOT_FOUND, NO_MEDIA].contains(&why.as_str()) { Fail::Fatal(why) } else { Fail::Retry(why) })?;
    std::fs::create_dir_all(&rec.dir).map_err(|e| Fail::Fatal(format!("could not create folder: {e}")))?;
    let picture = found.details().thumbnail;
    inner.update(id, |r| {
        r.media = true;
        r.status = Status::Downloading;
        if picture.is_some() && r.thumbnail != picture {
            r.thumbnail = picture.clone();
        }
    });
    let named = format!("{} {}", found.username, found.code);
    if rec.media_options.audio_only {
        // the sound of the post's first video, cut out of it
        let video = found.pieces.iter().find(|p| p.video).ok_or_else(|| Fail::Fatal(NO_VIDEO.into()))?;
        let ffmpeg = crate::media::find_tool("ffmpeg").ok_or_else(|| Fail::Fatal("Saving only the sound needs FFmpeg, which was not found".into()))?;
        let work = crate::media::work_dir(&rec.dir, id);
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| Fail::Fatal(format!("could not create folder: {e}")))?;
        let saved = async {
            let part = work.join("video.mp4");
            crate::postfiles::fetch(live, &video.url, SITE, &part).await?;
            let sound = work.join("sound.mp3");
            crate::media::assemble(live, Some(&ffmpeg), &[part], true, &sound).await?;
            let size = std::fs::metadata(&sound).map(|m| m.len()).unwrap_or(0);
            let name = crate::instagram::place(&sound, &rec.dir, &format!("{}.mp3", crate::probe::sanitize(&named)))?;
            live.downloaded.store(size, std::sync::atomic::Ordering::Relaxed);
            live.total_hint.store(size, std::sync::atomic::Ordering::Relaxed);
            inner.update(id, |r| {
                r.filename = name.clone();
                r.total = Some(size);
            });
            Ok(())
        }
        .await;
        crate::media::remove_work_dir(&rec.dir, id);
        return saved;
    }
    crate::postfiles::save(inner, id, live, rec, &named, SITE, &found.files()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn links_to_profiles_and_posts_are_told_apart() {
        assert_eq!(profile_of("https://www.threads.com/@some.one_9").as_deref(), Some("some.one_9"));
        assert_eq!(profile_of("https://threads.net/@someone/?hl=en").as_deref(), Some("someone"));
        assert_eq!(post_of("https://www.threads.com/@someone/post/DeB2wKzE6vb?xmt=abc"), Some((Some("someone".into()), "DeB2wKzE6vb".into())));
        assert_eq!(post_of("https://www.threads.net/t/DeB2wKzE6vb/"), Some((None, "DeB2wKzE6vb".into())));
        assert_eq!(profile_link("@someone").as_deref(), Some("https://www.threads.com/@someone"));
        for other in [
            "https://www.threads.com/",
            "https://www.threads.com/search",
            "https://www.threads.com/someone",
            "https://www.threads.com/@some one",
            "https://www.threads.com/@someone/replies",
            "https://www.threads.com/@someone/post/",
            "https://www.threads.com/@someone/post/a b",
            "https://notthreads.com/@someone",
            "https://www.instagram.com/@someone",
            "ftp://www.threads.com/@someone",
            "not a link",
        ] {
            assert_eq!(profile_of(other), None, "{other}");
            assert!(!is_post(other), "{other}");
        }
        assert_eq!(profile_of("https://www.threads.com/@someone/post/DeB2wKzE6vb"), None, "a post is not a profile");
    }

    /// A post as Threads writes it into a page.
    fn written(code: &str, by: &str, holds: serde_json::Value) -> serde_json::Value {
        let mut post = json!({
            "pk": "1", "code": code, "like_count": 12, "original_width": 1440, "original_height": 1920,
            "user": { "username": by, "full_name": "Some One", "pk": "9" },
            "caption": { "text": " Good lighting " },
            "image_versions2": { "candidates": [] },
        });
        post.as_object_mut().unwrap().extend(holds.as_object().unwrap().clone());
        post
    }

    fn sizes(name: &str) -> serde_json::Value {
        json!({ "candidates": [
            { "url": format!("https://cdn.test/{name}-640.jpg"), "width": 640, "height": 853 },
            { "url": format!("https://cdn.test/{name}-1440.jpg"), "width": 1440, "height": 1920 },
            { "url": "javascript:alert(1)", "width": 9000, "height": 9000 },
        ] })
    }

    #[test]
    fn a_profiles_page_gives_its_posts_and_what_each_holds() {
        let several = written("DfZkflAkw1c", "someone", json!({ "media_type": 8, "carousel_media": [
            { "image_versions2": sizes("a") },
            { "image_versions2": sizes("b"), "video_versions": [{ "type": 101, "url": "https://cdn.test/b.mp4" }] },
            { "image_versions2": { "candidates": [] } },
        ] }));
        let one = written("DeB2wKzE6vb", "someone", json!({ "media_type": 1, "image_versions2": sizes("c") }));
        let words = written("DbiBhpdEYPg", "someone", json!({ "media_type": 19 }));
        let another = written("DaVOjrYE-mP", "other.one", json!({ "media_type": 1, "image_versions2": sizes("d") }));
        // a post that quotes another: the quoted one is not this profile's post
        let quoting = written("DgF4xVyjh0V", "someone", json!({ "image_versions2": sizes("e"), "text_post_app_info": { "share_info": { "quoted_post": written("Dquoted1234", "other.one", json!({ "image_versions2": sizes("q") })) } } }));
        let data = json!({ "require": [["x", null, null, [{ "__bbox": { "result": { "data": { "mediaData": {
            "edges": [
                { "node": { "thread_items": [{ "post": several }] } },
                { "node": { "thread_items": [{ "post": one.clone() }, { "post": another }] } },
                { "node": { "thread_items": [{ "post": words }] } },
                { "node": { "thread_items": [{ "post": quoting }] } },
                { "node": { "thread_items": [{ "post": one }] } },
            ],
            "page_info": { "end_cursor": "abc", "has_next_page": true },
        } } } } }]]] });
        let html = format!(
            r#"<html><head><script type="application/json" data-sjs>{{"other":"image_versions2"}}</script>
            <script type="application/json" data-content-len="1" data-sjs>{data}</script>
            <script>var notData = "image_versions2";</script></head></html>"#
        );
        let page = read_page(&html);
        assert!(page.more);
        let codes: Vec<&str> = page.posts.iter().map(|p| p.code.as_str()).collect();
        assert_eq!(codes, vec!["DfZkflAkw1c", "DeB2wKzE6vb", "DaVOjrYE-mP", "DbiBhpdEYPg", "DgF4xVyjh0V"], "each post once, the quoted one left out");

        let post = &page.posts[0];
        assert_eq!((post.username.as_str(), post.full_name.as_deref(), post.text.as_deref(), post.likes), ("someone", Some("Some One"), Some("Good lighting"), Some(12)));
        assert_eq!(
            post.pieces,
            vec![
                Piece { url: "https://cdn.test/a-1440.jpg".into(), video: false, picture: Some("https://cdn.test/a-1440.jpg".into()) },
                Piece { url: "https://cdn.test/b.mp4".into(), video: true, picture: Some("https://cdn.test/b-1440.jpg".into()) },
            ],
            "the largest size of a photo; a video with its cover; what holds nothing left out"
        );
        assert_eq!(post.files(), vec![PostFile::whole("https://cdn.test/a-1440.jpg", "jpg"), PostFile::whole("https://cdn.test/b.mp4", "mp4")]);
        assert_eq!((post.kind(), page.posts[1].kind()), ("Post", "Photo"));
        assert!(page.posts[3].pieces.is_empty(), "a post of words holds nothing to save");

        let shown = page.posts[1].details();
        assert_eq!((shown.title.as_str(), shown.site.as_deref()), ("Photo by @someone", Some("Threads")));
        assert_eq!((shown.width, shown.height, shown.likes), (Some(1440), Some(1920), Some(12)));
        assert_eq!(shown.uploader_url.as_deref(), Some("https://www.threads.com/@someone"));
        assert_eq!(shown.thumbnail.as_deref(), Some("https://cdn.test/c-1440.jpg"));

        // a page with nothing in it: a private profile's, a missing one's, or no page at all
        for nothing in ["", "<html><body>Log in</body></html>", r#"<script type="application/json">{"image_versions2":1}</script>"#] {
            assert_eq!(read_page(nothing), Page::default(), "{nothing}");
        }
    }
}

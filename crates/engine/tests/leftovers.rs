//! What a download leaves in the download folder: the files that were
//! asked for, and nothing beside them. Everything is served by a small local
//! server; none of these tests needs the internet.
//!
//! The site downloads need yt-dlp and FFmpeg installed, so they are run on request:
//! `cargo test -p rushdownload-engine --test leftovers -- --ignored`

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rushdownload_engine::{Clip, Engine, MediaOptions, NewDownload, Settings, Status, TaskInfo};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rushdownload-leftovers-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An engine that leaves finished files where they were downloaded: these
/// tests look at the download folder itself.
fn engine(dir: &Path) -> Engine {
    let mut settings = Settings::new(dir.join("out"));
    settings.organize.enabled = false;
    // never download helper programs during tests
    settings.auto_update_tools = false;
    Engine::new(dir.join("state"), settings).unwrap()
}

/// Everything under `dir`, folders ("name/") and files, by its path from there.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let shown = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                out.push(format!("{shown}/"));
                walk(root, &path, out);
            } else {
                out.push(shown);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// Waits until the download has finished or failed.
async fn ended(engine: &Engine, id: u64) -> TaskInfo {
    for _ in 0..2400 {
        let t = engine.list().into_iter().find(|t| t.id == id).expect("the download is listed");
        if matches!(t.status, Status::Completed | Status::Failed) {
            // the folder is looked at once the download has let go of it
            tokio::time::sleep(Duration::from_millis(300)).await;
            return t;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out: {:?}", engine.list());
}

/// One file the server holds: its path, its kind and its bytes.
type Served = (&'static str, &'static str, Arc<Vec<u8>>);

/// Serves each path its own bytes, with ranges and HEAD, the way a plain
/// file host does. `delay` slows the body (per 32 KiB), so a test can stop
/// a download part-way.
async fn serve(files: Vec<Served>, delay: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let files = files.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 2048];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                }
                let asked = String::from_utf8_lossy(&buf).to_string();
                let path = asked.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                let head = asked.to_ascii_lowercase();
                let Some((_, kind, data)) = files.iter().find(|(p, _, _)| *p == path) else {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    return;
                };
                let range = head.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|r| {
                    let (a, b) = r.trim().split_once('-')?;
                    let a: usize = a.parse().ok()?;
                    let b: usize = b.parse().unwrap_or(data.len() - 1);
                    (a < data.len()).then(|| (a, b.min(data.len() - 1)))
                });
                let (header, body) = match range {
                    Some((a, b)) => (
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: {kind}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nContent-Range: bytes {a}-{b}/{}\r\nConnection: close\r\n\r\n",
                            b - a + 1,
                            data.len()
                        ),
                        &data[a..=b],
                    ),
                    None => (
                        format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()),
                        &data[..],
                    ),
                };
                if sock.write_all(header.as_bytes()).await.is_err() || head.starts_with("head ") {
                    let _ = sock.shutdown().await;
                    return;
                }
                for piece in body.chunks(32 * 1024) {
                    if sock.write_all(piece).await.is_err() {
                        return;
                    }
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                }
                let _ = sock.shutdown().await;
            });
        }
    });
    base
}

/// Bytes that look like nothing in particular, the same for the same seed.
fn noise(len: usize, mut x: u64) -> Arc<Vec<u8>> {
    Arc::new(
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect(),
    )
}

/* ---------- a torrent of which only some files are chosen ---------- */

fn bencoded(out: &mut Vec<u8>, text: &[u8]) {
    out.extend_from_slice(format!("{}:", text.len()).as_bytes());
    out.extend_from_slice(text);
}

/// Where a test torrent's pieces come from.
enum Source<'a> {
    /// A web seed: the server above stands in for the torrent's peers.
    WebSeed(&'a str),
    /// A tracker, which says who its peers are.
    Tracker(&'a str),
}

/// A `.torrent` of several files in the folder `name`.
fn torrent_of(name: &str, source: Source, files: &[(&[&str], &[u8])], piece_len: usize) -> Vec<u8> {
    let whole: Vec<u8> = files.iter().flat_map(|(_, data)| data.iter().copied()).collect();
    let mut pieces = Vec::new();
    for piece in whole.chunks(piece_len) {
        pieces.extend_from_slice(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, piece).as_ref());
    }
    let mut out = b"d".to_vec();
    if let Source::Tracker(tracker) = source {
        out.extend_from_slice(b"8:announce");
        bencoded(&mut out, tracker.as_bytes());
    }
    out.extend_from_slice(b"4:infod5:filesl");
    for (path, data) in files {
        out.extend_from_slice(format!("d6:lengthi{}e4:pathl", data.len()).as_bytes());
        for part in *path {
            bencoded(&mut out, part.as_bytes());
        }
        out.extend_from_slice(b"ee");
    }
    out.extend_from_slice(b"e4:name");
    bencoded(&mut out, name.as_bytes());
    out.extend_from_slice(format!("12:piece lengthi{piece_len}e6:pieces").as_bytes());
    bencoded(&mut out, &pieces);
    out.push(b'e');
    if let Source::WebSeed(seed) = source {
        out.extend_from_slice(b"8:url-list");
        bencoded(&mut out, seed.as_bytes());
    }
    out.push(b'e');
    out
}

/// The torrent library makes every file of a torrent when it starts, chosen
/// or not. Once the chosen ones are in, the others must not be left behind,
/// as empty files in folders of their own.
#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_downloaded_in_part_leaves_only_the_chosen_files() {
    // trackers only, and no listening port: nothing here needs either
    std::env::set_var("RUSHDOWNLOAD_NO_DHT", "1");
    let dir = temp_dir("torrent");
    let video = noise(300_000, 7);
    let notes = noise(900, 11);
    let sample = noise(100_000, 13);
    let second = noise(150_000, 17);
    let base = serve(
        vec![
            ("/Show/video.bin", "application/octet-stream", video.clone()),
            ("/Show/notes.nfo", "application/octet-stream", notes.clone()),
            ("/Show/Sample/sample.bin", "application/octet-stream", sample.clone()),
            ("/Show/second.bin", "application/octet-stream", second.clone()),
        ],
        Duration::ZERO,
    )
    .await;
    // The pieces do not end where the files do: the chosen files share
    // pieces with the ones on either side of them.
    let torrent = torrent_of(
        "Show",
        Source::WebSeed(&format!("{base}/")),
        &[(&["video.bin"], &video), (&["notes.nfo"], &notes), (&["Sample", "sample.bin"], &sample), (&["second.bin"], &second)],
        32 * 1024,
    );
    let file = dir.join("show.torrent");
    std::fs::write(&file, torrent).unwrap();
    let engine = engine(&dir);
    let add = |chosen: Option<Vec<usize>>| engine.add(NewDownload { url: file.to_string_lossy().into_owned(), torrent_files: chosen, ..Default::default() }).unwrap();

    // The first and the last file of four.
    let some = ended(&engine, add(Some(vec![0, 3]))).await;
    assert_eq!(some.status, Status::Completed, "{:?}", some.error);
    assert_eq!(tree(&some.path), ["second.bin", "video.bin"], "only the chosen files, and no folder for the others");
    assert_eq!(std::fs::read(some.path.join("video.bin")).unwrap(), *video);
    assert_eq!(std::fs::read(some.path.join("second.bin")).unwrap(), *second);

    // All of it: every file is wanted, the small ones too.
    let all = ended(&engine, add(None)).await;
    assert_eq!(all.status, Status::Completed, "{:?}", all.error);
    assert_ne!(all.path, some.path, "each download has a folder of its own");
    assert_eq!(tree(&all.path), ["Sample/", "Sample/sample.bin", "notes.nfo", "second.bin", "video.bin"]);
    assert_eq!(std::fs::read(all.path.join("Sample").join("sample.bin")).unwrap(), *sample);
    assert_eq!(std::fs::read(all.path.join("notes.nfo")).unwrap(), *notes);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same from real peers, the way the app downloads a torrent of several
/// files unless Settings says otherwise: each chosen file on a torrent
/// engine of its own. A peer here holds the whole torrent, and a tracker
/// here says where it is. From peers, a file that was not chosen is not
/// left empty: the piece it shares with a chosen file is written into it.
#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_fetched_from_peers_file_by_file_leaves_only_the_chosen_files() {
    use librqbit::{AddTorrent, AddTorrentOptions, ListenerMode, ListenerOptions, Session, SessionOptions};
    std::env::set_var("RUSHDOWNLOAD_NO_DHT", "1");
    let dir = temp_dir("torrent-peers");
    let files: [(&[&str], Arc<Vec<u8>>); 5] = [
        (&["video.bin"], noise(300_000, 7)),
        (&["notes.nfo"], noise(900, 11)),
        (&["Sample", "sample.bin"], noise(100_000, 13)),
        (&["second.bin"], noise(150_000, 17)),
        (&["cover.jpg"], noise(40_000, 19)),
    ];

    // The peer: it has every file, and takes connections on this computer only.
    let held = dir.join("seeding");
    for (path, data) in &files {
        let file = path.iter().fold(held.clone(), |p, part| p.join(part));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &**data).unwrap();
    }
    let peer = Session::new_with_opts(
        held.clone(),
        SessionOptions {
            dht: None,
            disable_trackers: true,
            disable_local_service_discovery: true,
            persistence: None,
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpOnly,
                listen_addr: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
                enable_upnp_port_forwarding: false,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    .expect("the peer starts");
    let port = peer.listen_addr().expect("the peer listens").port();

    // The tracker: whoever asks is told of that one peer.
    let mut answer = b"d8:intervali60e5:peers6:".to_vec();
    answer.extend_from_slice(&[127, 0, 0, 1]);
    answer.extend_from_slice(&port.to_be_bytes());
    answer.push(b'e');
    let base = serve(vec![("/announce", "text/plain", Arc::new(answer))], Duration::ZERO).await;
    let listed: Vec<(&[&str], &[u8])> = files.iter().map(|(path, data)| (*path, data.as_slice())).collect();
    let torrent = torrent_of("Show", Source::Tracker(&format!("{base}/announce")), &listed, 32 * 1024);
    let seeding = AddTorrentOptions { overwrite: true, output_folder: Some(held.to_string_lossy().into_owned()), ..Default::default() };
    peer.add_torrent(AddTorrent::from_bytes(torrent.clone()), Some(seeding)).await.expect("the peer has the torrent");

    let file = dir.join("show.torrent");
    std::fs::write(&file, torrent).unwrap();
    let engine = engine(&dir);
    assert!(engine.settings().torrent_files_apart, "each file on an engine of its own, as the app comes");
    // The first file and the fourth: both share pieces with files between and after them.
    let id = engine.add(NewDownload { url: file.to_string_lossy().into_owned(), torrent_files: Some(vec![0, 3]), ..Default::default() }).unwrap();
    let done = ended(&engine, id).await;
    assert_eq!(done.status, Status::Completed, "{:?}", done.error);
    assert_eq!(tree(&done.path), ["second.bin", "video.bin"], "only the chosen files, and no folder for the others");
    assert_eq!(std::fs::read(done.path.join("video.bin")).unwrap(), *files[0].1);
    assert_eq!(std::fs::read(done.path.join("second.bin")).unwrap(), *files[3].1);
    peer.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/* ---------- site downloads, through yt-dlp ---------- */

/// A real, short video with sound, made by FFmpeg.
fn real_video(dir: &Path, seconds: u32) -> Arc<Vec<u8>> {
    let out = dir.join("made.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc=duration={seconds}:size=320x240:rate=15"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
        .arg(&out)
        .status()
        .expect("FFmpeg is installed");
    assert!(status.success(), "FFmpeg made the test video");
    let bytes = std::fs::read(&out).unwrap();
    let _ = std::fs::remove_file(out);
    Arc::new(bytes)
}

/// A sign-in kept in the app, as a user who signed in to a site has: every
/// run of a helper program is handed a copy of it.
fn sign_in(engine: &Engine) {
    let file = engine.cookies_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "# Netscape HTTP Cookie File\n.example.test\tTRUE\t/\tTRUE\t2147483647\tsession\tsecret\n").unwrap();
}

fn site(link: String, media: MediaOptions) -> NewDownload {
    NewDownload { url: link, via_site: true, media, ..Default::default() }
}

/// A personal yt-dlp configuration that asks for the files people keep
/// beside their videos. The app's own downloads must not pick it up.
fn personal_ytdlp_config(dir: &Path) {
    let config = dir.join("config");
    std::fs::create_dir_all(config.join("yt-dlp")).unwrap();
    std::fs::write(config.join("yt-dlp").join("config"), "--write-info-json\n--write-description\n--write-thumbnail\n--write-subs\n").unwrap();
    // where yt-dlp looks for the user's configuration, on every system
    std::env::set_var("XDG_CONFIG_HOME", &config);
}

/// Needs yt-dlp and FFmpeg, but no internet.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn finished_site_downloads_leave_only_their_files() {
    let dir = temp_dir("finished");
    personal_ytdlp_config(&dir);
    let video = real_video(&dir, 40);
    let base = serve(vec![("/media/clip.mp4", "video/mp4", video.clone())], Duration::ZERO).await;
    let engine = engine(&dir);
    sign_in(&engine);
    let link = format!("{base}/media/clip.mp4");

    // The video: its streams are fetched by the app itself.
    let whole = ended(&engine, engine.add(site(link.clone(), MediaOptions::default())).unwrap()).await;
    assert_eq!(whole.status, Status::Completed, "{:?}", whole.error);
    assert_eq!(tree(&dir.join("out")), vec![whole.filename.clone()]);

    // Its sound alone: FFmpeg makes the MP3, and the video it came from goes.
    let sound = ended(&engine, engine.add(site(link.clone(), MediaOptions { audio_only: true, ..Default::default() })).unwrap()).await;
    assert_eq!(sound.status, Status::Completed, "{:?}", sound.error);
    assert!(sound.filename.ends_with(".mp3"), "{}", sound.filename);

    // A part of it: yt-dlp downloads this one itself, and it is the kind of
    // run a personal configuration would add its own files to.
    let clip = MediaOptions { clip: Some(Clip { start_ms: 5_000, end_ms: 15_000, exact: true }), ..Default::default() };
    let part = ended(&engine, engine.add(site(link, clip)).unwrap()).await;
    assert_eq!(part.status, Status::Completed, "{:?}", part.error);

    let mut wanted = vec![whole.filename, sound.filename, part.filename];
    wanted.sort();
    assert_eq!(tree(&dir.join("out")), wanted, "the three files asked for, and nothing else");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Needs yt-dlp, but no internet. A page with nothing on it to download:
/// the download fails, and its private folder (with the copy of the sign-in
/// yt-dlp was handed) must not stay behind.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_site_download_that_fails_leaves_nothing_behind() {
    let dir = temp_dir("failed");
    let page = Arc::new(b"<html><head><title>Nothing here</title></head><body><p>No video.</p></body></html>".to_vec());
    let base = serve(vec![("/page/empty", "text/html", page)], Duration::ZERO).await;
    let engine = engine(&dir);
    sign_in(&engine);

    let whole = ended(&engine, engine.add(site(format!("{base}/page/empty"), MediaOptions::default())).unwrap()).await;
    assert_eq!(whole.status, Status::Failed);
    assert_eq!(tree(&dir.join("out")), Vec::<String>::new(), "a failed download left files");

    // A transcript of it: what was read of the page is not kept either.
    let words = ended(&engine, engine.add(site(format!("{base}/page/empty"), MediaOptions { transcript: true, ..Default::default() })).unwrap()).await;
    assert_eq!(words.status, Status::Failed);
    assert_eq!(tree(&dir.join("out")), Vec::<String>::new(), "a failed transcript left files");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Needs yt-dlp, but no internet. A paused download keeps the pieces it
/// goes on from, and only those; removing it takes them away.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_paused_site_download_keeps_only_what_it_resumes_from() {
    let dir = temp_dir("paused");
    let data = noise(8 * 1024 * 1024, 5);
    let base = serve(vec![("/media/clip.mp4", "video/mp4", data.clone())], Duration::from_millis(25)).await;
    let engine = engine(&dir);
    sign_in(&engine);

    let id = engine.add(site(format!("{base}/media/clip.mp4"), MediaOptions::default())).unwrap();
    let mut under_way = false;
    for _ in 0..600 {
        let t = engine.list().into_iter().find(|t| t.id == id).unwrap();
        assert_ne!(t.status, Status::Failed, "{:?}", t.error);
        if t.downloaded > 256 * 1024 {
            under_way = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(under_way, "the download got going");
    engine.pause(id);
    for _ in 0..200 {
        let t = engine.list().into_iter().find(|t| t.id == id).unwrap();
        if t.status == Status::Paused && t.active_connections == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let kept = tree(&dir.join("out"));
    assert!(kept.iter().any(|name| name.ends_with(".part")), "the piece to go on from is kept: {kept:?}");
    assert!(kept.iter().all(|name| !name.contains("cookies")), "the copy of the sign-in is not: {kept:?}");

    // It goes on from there, and ends with the one file.
    engine.resume(id);
    let done = ended(&engine, id).await;
    assert_eq!(done.status, Status::Completed, "{:?}", done.error);
    assert_eq!(std::fs::read(&done.path).unwrap(), *data);
    assert_eq!(tree(&dir.join("out")), [done.filename]);
    let _ = std::fs::remove_dir_all(&dir);
}

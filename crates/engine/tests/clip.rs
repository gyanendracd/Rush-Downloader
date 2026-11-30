//! A part of a real video, by its link: the editor is given streams to
//! play, and the part alone is downloaded. Needs the internet, yt-dlp and
//! FFmpeg, so it only runs when asked for.
//!
//! RUSHDOWNLOAD_TEST_CLIP="<link> <link> ..."   (videos longer than 40 seconds)
//! RUSHDOWNLOAD_TEST_CLIP_LONG=1 also cuts a minute at full size, exactly
//! and not, and tells how long each took (videos longer than two minutes).
//! cargo test -p rushdownload-engine --test clip -- --ignored --nocapture

use std::sync::Arc;
use std::time::{Duration, Instant};

use rushdownload_engine::{Clip, Engine, MediaOptions, MemoryStore, NewDownload, Settings, Status};

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_part_of_a_video_is_played_and_downloaded_alone() {
    let links = std::env::var("RUSHDOWNLOAD_TEST_CLIP").expect("RUSHDOWNLOAD_TEST_CLIP");
    let dir = std::env::temp_dir().join(format!("rushdownload-clip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut settings = Settings::new(dir.join("out"));
    settings.organize.enabled = false;
    settings.auto_update_tools = false;
    let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();

    for link in links.split_whitespace() {
        println!("{link}");
        // What the editor plays while the part is chosen.
        let asked = Instant::now();
        let source = engine.clip_source(link).await.expect("opened for the editor");
        println!("  opened in {:.1}s: {:?}, {:?}s, picture {}, sound apart {}", asked.elapsed().as_secs_f64(), source.info.title, source.info.duration, source.video.is_some(), source.audio.is_some());
        assert!(source.info.duration.unwrap_or(0) > 40, "long enough to cut 10 seconds from");
        // Opened a second time, the page is not read again.
        let again = Instant::now();
        engine.clip_source(link).await.expect("opened again");
        println!("  opened again in {:.2}s", again.elapsed().as_secs_f64());
        assert!(again.elapsed() < Duration::from_secs(1), "the answer was kept");
        for (what, stream) in [("picture", &source.video), ("sound", &source.audio)] {
            let Some(stream) = stream else { continue };
            let first = engine.preview_chunk(stream, 0, None).await.expect("its first piece");
            println!("  {what}: {} bytes of {:?}, {}", first.bytes.len(), first.total, first.content_type);
            assert!(first.bytes.len() > 1000 && first.bytes.len() <= 1024 * 1024);
            assert!(first.total.is_some_and(|total| total >= first.bytes.len() as u64));
            // From the middle, as a player asks when it is moved along.
            let from = first.total.unwrap() / 2;
            let middle = engine.preview_chunk(stream, from, Some(from + 4095)).await.expect("a piece from the middle");
            assert_eq!((middle.start, middle.bytes.len()), (from, 4096));
        }
        assert!(engine.preview_chunk("no-such-stream", 0, None).await.is_err());

        // Ten seconds from half a minute in, and nothing else.
        let clip = Clip { start_ms: 30_000, end_ms: 40_500, exact: true };
        for audio_only in [false, true] {
            let id = engine
                .add(NewDownload { url: link.to_string(), via_site: true, media: MediaOptions { max_height: Some(360), audio_only, clip: Some(clip), ..Default::default() }, ..Default::default() })
                .unwrap();
            let started = Instant::now();
            let mut done = None;
            for _ in 0..720 {
                let task = engine.list().into_iter().find(|t| t.id == id).unwrap();
                if task.status == Status::Failed {
                    panic!("failed after {:.1}s: {:?}", started.elapsed().as_secs_f64(), task.error);
                }
                if task.status == Status::Completed {
                    done = Some(task);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let task = done.expect("saved in time");
            println!("  {} saved after {:.1}s as {:?}: {} bytes", if audio_only { "sound" } else { "clip" }, started.elapsed().as_secs_f64(), task.filename, task.total.unwrap_or(0));
            assert!(task.clip);
            assert!(task.filename.contains("clip 30s-40.5s"), "{}", task.filename);
            assert!(task.filename.ends_with(if audio_only { ".mp3" } else { ".mp4" }), "{}", task.filename);
            assert!(task.path.is_file() && task.total.unwrap_or(0) > 10_000);
            // RUSHDOWNLOAD_TEST_KEEP=1 leaves the files to be looked at.
            if std::env::var_os("RUSHDOWNLOAD_TEST_KEEP").is_some() {
                println!("  kept at {}", task.path.display());
            } else {
                engine.remove(id, true);
            }
        }
        // A minute at full size: how long it takes, and that it tells how far along it is.
        if std::env::var_os("RUSHDOWNLOAD_TEST_CLIP_LONG").is_some() {
            for exact in [false, true] {
                let clip = Clip { start_ms: 60_000, end_ms: 120_000, exact };
                let id = engine
                    .add(NewDownload { url: link.to_string(), via_site: true, media: MediaOptions { clip: Some(clip), ..Default::default() }, ..Default::default() })
                    .unwrap();
                let started = Instant::now();
                let mut shown = Vec::new();
                let task = loop {
                    let task = engine.list().into_iter().find(|t| t.id == id).unwrap();
                    match task.status {
                        Status::Failed => panic!("failed after {:.1}s: {:?}", started.elapsed().as_secs_f64(), task.error),
                        Status::Completed => break task,
                        _ => {}
                    }
                    if let Some(total) = task.total.filter(|total| *total > 0) {
                        let share = task.downloaded * 100 / total;
                        if shown.last() != Some(&share) {
                            shown.push(share);
                        }
                    }
                    assert!(started.elapsed() < Duration::from_secs(600), "saved in time");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                };
                println!("  a minute, {}: {:.1}s, {} bytes, progress shown {:?}", if exact { "exact" } else { "quick" }, started.elapsed().as_secs_f64(), task.total.unwrap_or(0), shown);
                assert!(shown.len() > 2, "it told how far along it was");
                engine.remove(id, true);
            }
        }
        // A part that ends before it starts is turned away.
        let backwards = Clip { start_ms: 9_000, end_ms: 4_000, exact: false };
        assert!(engine.add(NewDownload { url: link.to_string(), via_site: true, media: MediaOptions { clip: Some(backwards), ..Default::default() }, ..Default::default() }).is_err());
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if std::env::var_os("RUSHDOWNLOAD_TEST_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! A real video's transcript, by its link: the page says it has one, and it
//! is saved as a text file. Needs the internet and yt-dlp, so it only runs
//! when asked for.
//!
//! RUSHDOWNLOAD_TEST_TRANSCRIPT="<link> <link> ..."
//! cargo test -p rushdownload-engine --test transcript -- --ignored --nocapture

use std::sync::Arc;
use std::time::{Duration, Instant};

use rushdownload_engine::{Engine, MediaOptions, MemoryStore, NewDownload, Settings, Status};

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_videos_transcript_is_saved_as_text() {
    let links = std::env::var("RUSHDOWNLOAD_TEST_TRANSCRIPT").expect("RUSHDOWNLOAD_TEST_TRANSCRIPT");
    let dir = std::env::temp_dir().join(format!("rushdownload-transcript-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut settings = Settings::new(dir.join("out"));
    settings.organize.enabled = false;
    settings.auto_update_tools = false;
    let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();

    for link in links.split_whitespace() {
        println!("{link}");
        let info = engine.media_info(link).await.expect("looked up");
        println!("  {:?}: a transcript is on offer: {}", info.title, info.transcript);
        assert!(info.transcript, "the page lists subtitles or captions");

        let id = engine
            .add(NewDownload { url: link.to_string(), via_site: true, media: MediaOptions { transcript: true, ..Default::default() }, ..Default::default() })
            .unwrap();
        let started = Instant::now();
        let mut done = None;
        for _ in 0..480 {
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
        let text = std::fs::read_to_string(&task.path).unwrap();
        println!("  saved after {:.1}s as {:?}: {} bytes, {} paragraphs", started.elapsed().as_secs_f64(), task.filename, text.len(), text.split("\n\n").count());
        println!("{}", text.chars().take(700).collect::<String>());
        assert!(task.filename.ends_with(".txt"), "{}", task.filename);
        assert_eq!(task.total, Some(text.len() as u64));
        // It opens with the video's title and link, and the words follow.
        assert!(text.starts_with(&info.title), "{text}");
        assert!(text.lines().nth(1).is_some_and(|l| l.starts_with("http")), "{text}");
        assert!(text.split("\n\n").nth(1).is_some_and(|words| words.split_whitespace().count() > 5), "{text}");
        // Nothing of the subtitle file's own marks is left in it.
        assert!(!text.contains("-->") && !text.contains("<c>") && !text.contains("WEBVTT"), "{text}");
        // Its working folder is gone, and only the text file is left.
        let left: Vec<String> = std::fs::read_dir(dir.join("out")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(left, vec![task.filename.clone()], "{left:?}");
        engine.remove(id, true);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

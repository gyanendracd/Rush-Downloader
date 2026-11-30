//! A real video page on any site, by its link: it is looked up, and a
//! download of it gets under way. Needs the internet, yt-dlp and FFmpeg, so
//! it only runs when asked for; the download is stopped once bytes are in.
//!
//! RUSHDOWNLOAD_TEST_SITE="<link> <link> ..."
//! cargo test -p rushdownload-engine --test site -- --ignored --nocapture

use std::sync::Arc;
use std::time::{Duration, Instant};

use rushdownload_engine::{Engine, MediaOptions, MemoryStore, NewDownload, Settings, Status};

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_video_page_is_looked_up_and_its_download_gets_under_way() {
    let links = std::env::var("RUSHDOWNLOAD_TEST_SITE").expect("RUSHDOWNLOAD_TEST_SITE");
    let dir = std::env::temp_dir().join(format!("rushdownload-site-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // RUSHDOWNLOAD_TEST_COOKIES=<cookies.txt> tries it with sign-ins kept in the app.
    if let Ok(cookies) = std::env::var("RUSHDOWNLOAD_TEST_COOKIES") {
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::copy(cookies, dir.join("state").join("cookies.txt")).unwrap();
    }
    let mut settings = Settings::new(dir.join("out"));
    settings.organize.enabled = false;
    settings.auto_update_tools = false;
    let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();

    for link in links.split_whitespace() {
        println!("{link}");
        println!("  a profile, read from the link: {:?}", engine.profile_of(link));
        let asked = Instant::now();
        let info = engine.media_info(link).await;
        println!("  looked up in {:.1}s: {:?}", asked.elapsed().as_secs_f64(), info.as_ref().map(|i| (&i.title, &i.site, i.duration, &i.heights)));
        let info = info.expect("looked up");
        assert!(!info.title.is_empty());

        let id = engine
            .add(NewDownload { url: link.to_string(), via_site: true, media: MediaOptions { max_height: Some(360), audio_only: false, ..Default::default() }, ..Default::default() })
            .unwrap();
        let started = Instant::now();
        let mut under_way = None;
        for _ in 0..480 {
            let task = engine.list().into_iter().find(|t| t.id == id).unwrap();
            if task.status == Status::Failed {
                panic!("failed after {:.1}s: {:?}", started.elapsed().as_secs_f64(), task.error);
            }
            if task.downloaded > 0 || task.status == Status::Completed {
                under_way = Some(task);
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let task = under_way.expect("under way in time");
        println!("  under way after {:.1}s: {:?} {} of {:?} bytes, as {:?}", started.elapsed().as_secs_f64(), task.status, task.downloaded, task.total, task.filename);
        engine.remove(id, true);
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

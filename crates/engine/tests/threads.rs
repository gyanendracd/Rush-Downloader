//! A real Threads profile and a real Threads post, read and downloaded as
//! any visitor sees them, with no sign-in and neither site program. Needs
//! the internet, so it only runs when asked for:
//!
//! RUSHDOWNLOAD_TEST_THREADS=<profile link> [RUSHDOWNLOAD_TEST_THREADS_POST=<post link>]
//! cargo test -p rushdownload-engine --test threads -- --ignored --nocapture

use std::sync::Arc;
use std::time::Duration;

use rushdownload_engine::{Engine, MemoryStore, NewDownload, Settings, Status, TaskInfo};

async fn finished(engine: &Engine, id: u64) -> TaskInfo {
    for _ in 0..720 {
        let task = engine.list().into_iter().find(|t| t.id == id).unwrap();
        if matches!(task.status, Status::Completed | Status::Failed) {
            return task;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("did not finish in time");
}

fn files_under(dir: &std::path::Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            found.push((path.strip_prefix(dir.parent().unwrap_or(dir)).unwrap_or(&path).display().to_string(), entry.metadata().map(|m| m.len()).unwrap_or(0)));
        }
    }
    found.sort();
    found
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_profile_and_a_post_download_as_a_visitor_sees_them() {
    let profile = std::env::var("RUSHDOWNLOAD_TEST_THREADS").expect("RUSHDOWNLOAD_TEST_THREADS");
    let dir = std::env::temp_dir().join(format!("rushdownload-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut settings = Settings::new(dir.join("out"));
    settings.organize.enabled = false;
    settings.auto_update_tools = false;
    let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();

    // the profile: recognised from its link, counted, then fetched
    let who = engine.profile_of(&profile).expect("a profile");
    println!("{profile}: {} / {}", who.site, who.name);
    assert_eq!(who.site, "Threads");
    let face = engine.profile_face(&profile).await;
    println!("  face: name {:?}, picture {}, about {:?}", face.name, face.picture.is_some(), face.about.as_deref().map(|a| a.chars().take(40).collect::<String>()));
    let listed = engine.playlist_info(&profile).await.expect("its posts are counted");
    println!("  on its page for a visitor: {} videos, {} photos, more: {}", listed.count, listed.photos, listed.more);
    assert!(listed.count + listed.photos > 0);

    let id = engine.add(NewDownload { url: profile.clone(), ..Default::default() }).unwrap();
    let task = finished(&engine, id).await;
    assert_eq!(task.status, Status::Completed, "{:?}", task.error);
    let saved = files_under(&task.path);
    println!("  saved into {:?}: {} files, {} bytes", task.filename, saved.len(), task.total.unwrap_or(0));
    for (name, size) in saved.iter().take(6) {
        println!("    {name} ({size} bytes)");
    }
    assert_eq!(task.filename, who.name, "a folder named after the profile");
    assert_eq!(saved.len() as u64, listed.count + listed.photos, "every photo and video its page carries");
    assert!(saved.iter().all(|(name, size)| *size > 1000 && !name.contains(".part")), "{saved:?}");
    assert!(engine.items(id).len() == saved.len(), "and each is listed with the download");

    // one post, by its own link
    if let Ok(post) = std::env::var("RUSHDOWNLOAD_TEST_THREADS_POST") {
        let info = engine.media_info(&post).await.expect("looked up");
        println!("{post}: {} | {:?} | {:?}x{:?} | by {:?} | thumbnail {}", info.title, info.site, info.width, info.height, info.uploader, info.thumbnail.is_some());
        assert_eq!(info.site.as_deref(), Some("Threads"));
        let id = engine.add(NewDownload { url: post.clone(), via_site: true, ..Default::default() }).unwrap();
        let task = finished(&engine, id).await;
        assert_eq!(task.status, Status::Completed, "{:?}", task.error);
        let saved = if task.path.is_dir() { files_under(&task.path) } else { vec![(task.filename.clone(), task.total.unwrap_or(0))] };
        println!("  saved as {:?}: {saved:?}", task.filename);
        assert!(!saved.is_empty() && saved.iter().all(|(_, size)| *size > 1000));
    }

    // what is not there is said so
    let gone = engine.media_info("https://www.threads.com/@zz_no_such_profile_91827364/post/Dzzzzzzzzzz").await.err().unwrap_or_default();
    println!("no such post: {gone}");
    assert!(!gone.is_empty());
    let nobody = engine.playlist_info("https://www.threads.com/@zz_no_such_profile_91827364").await.err().unwrap_or_default();
    println!("no such profile: {nobody}");
    assert!(!nobody.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

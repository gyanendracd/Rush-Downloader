//! A real Twitch channel, pasted by its own link ("twitch.tv/someone"): it
//! is taken as the channel's profile, its kept videos are counted, and a
//! download of it lists and starts on those videos, not on the channel's
//! live broadcast. Needs the internet and yt-dlp, so it only runs when
//! asked for; the download is stopped as soon as it is seen to be under way.
//!
//! RUSHDOWNLOAD_TEST_TWITCH="<channel link> <channel link> ..."
//! cargo test -p rushdownload-engine --test twitch -- --ignored --nocapture

use std::sync::Arc;
use std::time::Duration;

use rushdownload_engine::{Engine, ItemState, MemoryStore, NewDownload, Settings, Status};

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_channels_own_link_is_its_profile_not_its_live_broadcast() {
    let links = std::env::var("RUSHDOWNLOAD_TEST_TWITCH").expect("RUSHDOWNLOAD_TEST_TWITCH");
    let dir = std::env::temp_dir().join(format!("rushdownload-twitch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut settings = Settings::new(dir.join("out"));
    settings.organize.enabled = false;
    settings.auto_update_tools = false;
    let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();

    for link in links.split_whitespace() {
        let who = engine.profile_of(link).expect("a profile");
        println!("{link}: {} / {}", who.site, who.name);
        assert_eq!(who.site, "Twitch");
        let listed = engine.playlist_info(link).await.expect("its videos are listed");
        println!("  {} | {} videos, more: {}", listed.title, listed.count, listed.more);
        assert!(listed.count >= 2, "a channel's kept videos, not one live broadcast");

        let id = engine.add(NewDownload { url: link.to_string(), ..Default::default() }).unwrap();
        // under way: the list of its videos has come, and one of them is being fetched
        let mut seen = None;
        for _ in 0..360 {
            let task = engine.list().into_iter().find(|t| t.id == id).unwrap();
            let items = engine.items(id);
            if task.status == Status::Failed {
                panic!("failed: {:?}", task.error);
            }
            // (a broadcast still going out is not one of them: it would be
            // recorded for as long as it runs, and never say how far it is)
            let fetching = items.iter().any(|item| matches!(item.state, ItemState::Downloading));
            if items.len() >= 2 && fetching && task.current.as_ref().is_some_and(|c| c.downloaded > 0) {
                seen = Some((task, items));
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let (task, items) = seen.expect("under way in time");
        let current = task.current.clone().expect("a video being fetched");
        println!("  saving into {:?}: {} items listed, {} bytes in so far", task.filename, items.len(), task.downloaded);
        println!("  fetching now: {} ({} of {:?} bytes)", current.name, current.downloaded, current.total);
        for (n, item) in items.iter().enumerate().take(3) {
            println!("    {} {:?} {} | picture {}", n + 1, item.state, item.title, item.thumbnail.is_some());
        }
        // every video in the list comes with its picture, waiting or not
        let pictured = items.iter().filter(|item| item.thumbnail.is_some()).count();
        println!("  {pictured} of {} listed with a picture", items.len());
        assert!(pictured * 10 >= items.len() * 9, "{pictured} of {}", items.len());
        assert!(task.thumbnail.is_some(), "and the download has one of its own");
        assert_eq!(task.filename, who.name, "a folder named after the channel");
        engine.remove(id, true);
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

//! What the Home card shows for a real profile link: whose it is, its
//! picture, what it says about itself and its numbers. Needs the internet
//! (and gallery-dl or yt-dlp for the counts), so it only runs when asked for:
//!
//! RUSHDOWNLOAD_TEST_CARD="<profile link> <profile link> ..."
//! cargo test -p rushdownload-engine --test card -- --ignored --nocapture

use std::sync::Arc;

use rushdownload_engine::{Engine, MemoryStore, Settings};

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_profile_link_fills_its_card() {
    let links = std::env::var("RUSHDOWNLOAD_TEST_CARD").expect("RUSHDOWNLOAD_TEST_CARD");
    let dir = std::env::temp_dir().join(format!("rushdownload-card-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut settings = Settings::new(dir.join("out"));
    settings.auto_update_tools = false;
    let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();

    for link in links.split_whitespace() {
        println!("{link}");
        let read = engine.profile_of(link);
        println!("  read from the link: {read:?}");
        let who = match read {
            Some(who) => who,
            None => engine.collection_of(link).await.expect("a profile or collection"),
        };
        println!("  profile: {} / {} (by {:?})", who.site, who.name, who.by);
        let face = engine.profile_face(link).await;
        println!(
            "  face: name {:?} | @{:?} | picture {:?} | about {:?} | posts {:?} followers {:?} following {:?}",
            face.name,
            face.username,
            face.picture.as_deref().map(|p| p.chars().take(60).collect::<String>()),
            face.about.as_deref().map(|a| a.chars().take(70).collect::<String>()),
            face.posts,
            face.followers,
            face.following
        );
        let stats = engine.profile_stats(link).await;
        println!("  stats: name {:?} | posts {:?} followers {:?} following {:?} | picture {}", stats.name, stats.posts, stats.followers, stats.following, stats.picture.is_some());
        match engine.playlist_info(link).await {
            Ok(info) => println!("  counted: {} | {} videos, {} photos, more: {}", info.title, info.count, info.photos, info.more),
            Err(e) => println!("  counting failed: {e}"),
        }
        // the card is not empty: whose profile it is
        // (its picture too, where the profile has one of its own)
        assert!(face.name.is_some() || stats.name.is_some(), "a name for the card");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

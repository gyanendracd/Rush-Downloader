//! The editor's projects, rendered for real: sample videos and pictures are
//! made with FFmpeg, edited, and the finished files read back. Needs FFmpeg
//! on this computer; without it each test says so and passes.
//!
//! cargo test -p rushdownload-engine --test edit -- --nocapture

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rushdownload_engine::{
    Canvas, ClipKind, EditClip, EditProject, Engine, ExportFormat, ExportSettings, Fit, ImageLayer, Look, MemoryStore, Motion, Settings, SoundLayer, TextLayer, Transition, VideoLayer, View,
};

fn ffmpeg() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
}

fn run(ffmpeg: &Path, args: &[&str]) {
    let out = Command::new(ffmpeg).args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A folder of samples and an engine that saves into it. The engine renders
/// one project at a time, so the tests here take turns.
struct Bench {
    dir: PathBuf,
    engine: Engine,
    ffmpeg: PathBuf,
    _turn: std::sync::MutexGuard<'static, ()>,
}

static TURN: Mutex<()> = Mutex::new(());

impl Bench {
    fn new(name: &str) -> Option<Bench> {
        let Some(ffmpeg) = ffmpeg() else {
            println!("FFmpeg is not installed: nothing rendered");
            return None;
        };
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("rushdownload-edit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut settings = Settings::new(dir.join("out"));
        settings.organize.enabled = false;
        settings.auto_update_tools = false;
        let engine = Engine::with_secrets(dir.join("state"), settings, Arc::new(MemoryStore::default())).unwrap();
        Some(Bench { dir, engine, ffmpeg, _turn: turn })
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// A wide test picture with a tone, an upright one without sound, and two pictures.
    fn samples(&self) {
        let f = &self.ffmpeg;
        run(f, &["-f", "lavfi", "-i", "testsrc=duration=4:size=320x240:rate=25", "-f", "lavfi", "-i", "sine=frequency=440:duration=4", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", &self.path("wide.mp4")]);
        run(f, &["-f", "lavfi", "-i", "testsrc2=duration=3:size=240x320:rate=25", "-pix_fmt", "yuv420p", &self.path("upright.mp4")]);
        run(f, &["-f", "lavfi", "-i", "color=c=0x3366cc:s=200x100", "-frames:v", "1", &self.path("still.png")]);
        run(f, &["-f", "lavfi", "-i", "color=c=red:s=64x64", "-frames:v", "1", &self.path("sticker.png")]);
        run(f, &["-f", "lavfi", "-i", "color=c=red:s=160x120:rate=25:duration=2", "-pix_fmt", "yuv420p", &self.path("red.mp4")]);
    }

    /// One frame of a video, as red, green and blue at its middle.
    fn middle_colour(&self, video: &Path, at: &str) -> [u8; 3] {
        let out = Command::new(&self.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-ss", at, "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-vf", "crop=8:8,scale=1:1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        [out.stdout[0], out.stdout[1], out.stdout[2]]
    }

    /// What `ffmpeg -i` says of a file.
    fn report(&self, file: &Path) -> String {
        let out = Command::new(&self.ffmpeg).args(["-hide_banner", "-i"]).arg(file).output().unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if std::env::var_os("RUSHDOWNLOAD_TEST_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&self.dir);
        } else {
            println!("kept at {}", self.dir.display());
        }
    }
}

fn clip(kind: ClipKind, source: String, start_ms: u64, end_ms: u64) -> EditClip {
    EditClip { kind, source, start_ms, end_ms, speed: 1.0, volume: 1.0, muted: false, rotate: 0, flip_h: false, flip_v: false, look: Look::default(), transition: None, motion: None, reverse: false, freeze: false }
}

#[tokio::test(flavor = "multi_thread")]
async fn files_and_pictures_are_looked_at_and_played() {
    let Some(bench) = Bench::new("media") else { return };
    bench.samples();
    let wide = bench.engine.edit_media(&bench.path("wide.mp4")).await.unwrap();
    assert_eq!((wide.kind, wide.width, wide.height, wide.has_audio), (ClipKind::File, Some(320), Some(240), true));
    assert!(wide.duration_ms.is_some_and(|d| (3900..=4100).contains(&d)), "{:?}", wide.duration_ms);
    let upright = bench.engine.edit_media(&bench.path("upright.mp4")).await.unwrap();
    assert_eq!((upright.width, upright.height, upright.has_audio), (Some(240), Some(320), false));
    let still = bench.engine.edit_media(&bench.path("still.png")).await.unwrap();
    assert_eq!((still.kind, still.width, still.height, still.duration_ms), (ClipKind::Image, Some(200), Some(100), None));

    // The player reads the file a piece at a time, as it reads a site's stream.
    let stream = wide.stream.expect("an .mp4 plays in the editor");
    let size = std::fs::metadata(bench.path("wide.mp4")).unwrap().len();
    let first = bench.engine.preview_chunk(&stream, 0, Some(99)).await.unwrap();
    assert_eq!((first.start, first.bytes.len(), first.total, first.content_type), (0, 100, Some(size), "video/mp4"));
    let last = bench.engine.preview_chunk(&stream, size - 10, None).await.unwrap();
    assert_eq!(last.bytes.len(), 10);
    assert!(bench.engine.preview_chunk(&stream, size, None).await.is_err());
    // A picture is given whole, as an image asks for it in one go.
    run(&bench.ffmpeg, &["-f", "lavfi", "-i", "nullsrc=s=1400x1400,geq=random(1)*255:128:128", "-frames:v", "1", &bench.path("large.png")]);
    let large = bench.engine.edit_media(&bench.path("large.png")).await.unwrap();
    let size = std::fs::metadata(bench.path("large.png")).unwrap().len();
    assert!(size > 1024 * 1024, "{size}");
    let whole = bench.engine.preview_chunk(&large.stream.unwrap(), 0, None).await.unwrap();
    assert_eq!((whole.bytes.len() as u64, whole.content_type), (size, "image/png"));
    assert_eq!(bench.engine.preview_chunk(&still.stream.unwrap(), 0, None).await.unwrap().content_type, "image/png");

    assert!(bench.engine.edit_media(&bench.path("missing.mp4")).await.is_err());
    std::fs::write(bench.dir.join("notes.txt"), "not a video").unwrap();
    assert!(bench.engine.edit_media(&bench.path("notes.txt")).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_is_rendered_into_one_file() {
    let Some(bench) = Bench::new("render") else { return };
    bench.samples();
    let mut first = clip(ClipKind::File, bench.path("wide.mp4"), 500, 3500);
    first.speed = 2.0;
    first.rotate = 90;
    first.look.filter = "vivid".into();
    first.volume = 0.5;
    let mut second = clip(ClipKind::File, bench.path("upright.mp4"), 0, 3000);
    second.flip_h = true;
    second.look.warmth = 0.2;
    let picture = clip(ClipKind::Image, bench.path("still.png"), 0, 1500);
    let project = EditProject {
        name: "Holiday: day 1".into(),
        clips: vec![first, second, picture],
        texts: vec![TextLayer {
            text: "Day one\nby the sea".into(),
            start_ms: 200,
            end_ms: 5000,
            x: 0.5,
            y: 0.75,
            size: 0.06,
            color: "#ffffff".into(),
            background: Some("#000000".into()),
            font: "sans".into(),
            bold: true,
            fade: true,
        }],
        images: vec![ImageLayer { path: bench.path("sticker.png"), start_ms: 1000, end_ms: 4000, x: 0.8, y: 0.15, width: 0.2, opacity: 0.9 }],
        canvas: Canvas { aspect: "9:16".into(), fit: Fit::Blur, background: "#000000".into() },
        export: ExportSettings { size: 240, fps: 24, format: ExportFormat::Mp4 },
        ..Default::default()
    };
    let seen = Arc::new(Mutex::new(Vec::<f64>::new()));
    let told = seen.clone();
    let out = bench.engine.render_edit(project.clone(), move |at| told.lock().unwrap().push(at)).await.expect("rendered");
    println!("{}", out.display());
    // A name with a colon in it is made safe, in the downloads folder.
    assert_eq!(out, bench.dir.join("out").join("Holiday_ day 1.mp4"));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.first(), Some(&0.0));
    assert_eq!(seen.last(), Some(&1.0));
    assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");

    let done = bench.engine.edit_media(&out.to_string_lossy()).await.unwrap();
    // 3 seconds at twice the speed, 3 seconds, and the picture's 1.5.
    assert_eq!((done.width, done.height, done.has_audio), (Some(240), Some(426), true));
    let length = done.duration_ms.unwrap();
    assert!((5900..=6150).contains(&length), "{length} ms");
    let report = bench.report(&out);
    assert!(report.contains("h264") && report.contains("aac") && report.contains("24 fps"), "{report}");

    // Again: the first file keeps its name.
    let again = bench.engine.render_edit(project, |_| {}).await.unwrap();
    assert_eq!(again.file_name().unwrap(), "Holiday_ day 1 (2).mp4");
    assert!(!std::fs::read_dir(bench.dir.join("out")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".part")));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sound_alone_is_an_mp3() {
    let Some(bench) = Bench::new("mp3") else { return };
    bench.samples();
    let mut quiet = clip(ClipKind::File, bench.path("wide.mp4"), 0, 2000);
    quiet.muted = true;
    let project = EditProject {
        name: "Tone".into(),
        clips: vec![clip(ClipKind::File, bench.path("wide.mp4"), 1000, 3000), quiet],
        export: ExportSettings { size: 720, fps: 30, format: ExportFormat::Mp3 },
        ..Default::default()
    };
    let out = bench.engine.render_edit(project, |_| {}).await.unwrap();
    assert_eq!(out.extension().unwrap(), "mp3");
    let report = bench.report(&out);
    assert!(report.contains("Audio: mp3") && !report.contains("Video:"), "{report}");
    assert!(report.contains("Duration: 00:00:04.0") || report.contains("Duration: 00:00:03.9"), "{report}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_changes_the_colours_as_the_interface_shows_them() {
    let Some(bench) = Bench::new("look") else { return };
    bench.samples();
    let render = |look: Look| {
        let mut red = clip(ClipKind::File, bench.path("red.mp4"), 0, 1000);
        red.look = look;
        let project = EditProject {
            name: "Red".into(),
            clips: vec![red],
            canvas: Canvas { aspect: "1:1".into(), fit: Fit::Fill, background: "#000000".into() },
            export: ExportSettings { size: 144, fps: 25, format: ExportFormat::Mp4 },
            ..Default::default()
        };
        bench.engine.render_edit(project, |_| {})
    };
    let plain = render(Look::default()).await.unwrap();
    let [r, g, b] = bench.middle_colour(&plain, "0.5");
    assert!(r > 200 && g < 50 && b < 50, "red stays red: {r} {g} {b}");

    let mono = render(Look { filter: "mono".into(), ..Look::default() }).await.unwrap();
    let [r, g, b] = bench.middle_colour(&mono, "0.5");
    assert!(r.abs_diff(g) < 12 && g.abs_diff(b) < 12, "mono is grey: {r} {g} {b}");
    // CSS's grayscale() of pure red: 0.2126 of full, then contrast 1.1 around the middle.
    let expected = ((0.2126 * 255.0 - 127.5) * 1.1 + 127.5) as i32;
    assert!((r as i32 - expected).abs() < 14, "{r} against {expected}");

    let dark = render(Look { brightness: 0.5, ..Look::default() }).await.unwrap();
    let [r, _, _] = bench.middle_colour(&dark, "0.5");
    assert!((110..=145).contains(&r), "half as bright: {r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_can_be_stopped_and_only_one_runs_at_a_time() {
    let Some(bench) = Bench::new("stop") else { return };
    bench.samples();
    // A long picture at a large size: long enough to stop on the way.
    let project = EditProject {
        name: "Long".into(),
        clips: vec![clip(ClipKind::Image, bench.path("still.png"), 0, 600_000)],
        export: ExportSettings { size: 1080, fps: 60, format: ExportFormat::Mp4 },
        ..Default::default()
    };
    let engine = bench.engine.clone();
    let long = tokio::spawn({
        let project = project.clone();
        async move { engine.render_edit(project, |_| {}).await }
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let refused = bench.engine.render_edit(project, |_| {}).await;
    assert!(refused.unwrap_err().contains("Another video"));
    bench.engine.cancel_render();
    let stopped = tokio::time::timeout(Duration::from_secs(20), long).await.expect("stopped in time").unwrap();
    assert_eq!(stopped.unwrap_err(), "Export stopped");
    let left: Vec<_> = std::fs::read_dir(bench.dir.join("out")).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");

    // A project that cannot be rendered says why before FFmpeg starts.
    let empty = EditProject::default();
    assert!(bench.engine.render_edit(empty, |_| {}).await.unwrap_err().contains("Add a clip"));
}

impl Bench {
    /// How loud a stretch of a file's sound is, on average, in dB (-91 for silence).
    fn loudness(&self, file: &Path, from: &str, length: &str) -> f64 {
        let out = Command::new(&self.ffmpeg)
            .args(["-hide_banner", "-ss", from, "-t", length, "-i"])
            .arg(file)
            .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        said.lines()
            .find_map(|l| l.split("mean_volume:").nth(1))
            .and_then(|v| v.trim().trim_end_matches("dB").trim().parse().ok())
            .unwrap_or_else(|| panic!("no loudness in {said}"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn clips_blend_into_each_other_and_the_video_fades_in() {
    let Some(bench) = Bench::new("blend") else { return };
    bench.samples();
    run(&bench.ffmpeg, &["-f", "lavfi", "-i", "color=c=blue:s=160x120:rate=25:duration=2", "-pix_fmt", "yuv420p", &bench.path("blue.mp4")]);
    let mut red = clip(ClipKind::File, bench.path("red.mp4"), 0, 2000);
    red.transition = Some(Transition { kind: "fade".into(), ms: 1000 });
    let mut blue = clip(ClipKind::File, bench.path("blue.mp4"), 0, 2000);
    // A straight cut after a blend, then a picture.
    blue.transition = None;
    let mut wide = clip(ClipKind::File, bench.path("wide.mp4"), 0, 2000);
    wide.transition = Some(Transition { kind: "circle".into(), ms: 500 });
    let picture = clip(ClipKind::Image, bench.path("still.png"), 0, 1000);
    let project = EditProject {
        name: "Blend".into(),
        clips: vec![red, blue, wide, picture],
        canvas: Canvas { aspect: "4:5".into(), fit: Fit::Fill, background: "#000000".into() },
        export: ExportSettings { size: 160, fps: 25, format: ExportFormat::Mp4 },
        fade_in_ms: 600,
        ..Default::default()
    };
    assert_eq!(project.length(), 2.0 + 2.0 + 2.0 + 1.0 - 1.0 - 0.5);
    let out = bench.engine.render_edit(project, |_| {}).await.expect("rendered");
    let length = bench.engine.edit_media(&out.to_string_lossy()).await.unwrap().duration_ms.unwrap();
    assert!((5400..=5650).contains(&length), "{length} ms");

    // Rising from black, then red, then red and blue at once, then blue.
    let [r, g, b] = bench.middle_colour(&out, "0");
    assert!(r < 40 && g < 40 && b < 40, "starts black: {r} {g} {b}");
    let [r, _, b] = bench.middle_colour(&out, "0.8");
    assert!(r > 200 && b < 50, "red: {r} {b}");
    let [r, _, b] = bench.middle_colour(&out, "1.5");
    assert!(r > 70 && b > 70, "half red, half blue: {r} {b}");
    let [r, _, b] = bench.middle_colour(&out, "2.6");
    assert!(r < 50 && b > 200, "blue: {r} {b}");
}

#[tokio::test(flavor = "multi_thread")]
async fn music_plays_under_the_clips_from_its_moment() {
    let Some(bench) = Bench::new("music") else { return };
    bench.samples();
    run(&bench.ffmpeg, &["-f", "lavfi", "-i", "sine=frequency=880:duration=6", "-c:a", "libmp3lame", &bench.path("song.mp3")]);
    let song = bench.engine.edit_media(&bench.path("song.mp3")).await.unwrap();
    assert_eq!((song.kind, song.width, song.has_audio), (ClipKind::Sound, None, true));
    assert!(song.duration_ms.is_some_and(|d| (5900..=6100).contains(&d)), "{:?}", song.duration_ms);
    let stream = song.stream.expect("an .mp3 plays in the editor");
    assert_eq!(bench.engine.preview_chunk(&stream, 0, Some(9)).await.unwrap().content_type, "audio/mpeg");

    // The upright sample has no sound: only the music is heard, from 1s to 2.5s.
    let project = EditProject {
        name: "Music".into(),
        clips: vec![clip(ClipKind::File, bench.path("upright.mp4"), 0, 3000)],
        sounds: vec![SoundLayer { path: song.path.clone(), start_ms: 1000, end_ms: 2500, from_ms: 3000, volume: 1.0, fade_in_ms: 0, fade_out_ms: 0 }],
        export: ExportSettings { size: 240, fps: 25, format: ExportFormat::Mp4 },
        ..Default::default()
    };
    let out = bench.engine.render_edit(project.clone(), |_| {}).await.expect("rendered");
    assert!(bench.loudness(&out, "0", "0.9") < -80.0);
    assert!(bench.loudness(&out, "1.2", "1.1") > -25.0);
    assert!(bench.loudness(&out, "2.6", "0.4") < -80.0);

    // A sound file is not a clip.
    let mut wrong = project;
    wrong.clips[0] = clip(ClipKind::Sound, song.path, 0, 3000);
    assert!(bench.engine.render_edit(wrong, |_| {}).await.unwrap_err().contains("sound track"));
}

impl Bench {
    /// One frame's colour at a point, given as shares of its width and height.
    fn colour_at(&self, video: &Path, at: &str, x: f64, y: f64) -> [u8; 3] {
        let out = Command::new(&self.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-ss", at, "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-vf", &format!("crop=w=4:h=4:x=iw*{x}-2:y=ih*{y}-2,scale=1:1"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        [out.stdout[0], out.stdout[1], out.stdout[2]]
    }
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 180 && g < 70 && b < 70
}
fn is_blue([r, g, b]: [u8; 3]) -> bool {
    r < 70 && g < 70 && b > 180
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_zooms_in_and_pans_across() {
    let Some(bench) = Bench::new("motion") else { return };
    let f = &bench.ffmpeg;
    // Black with a white box in the middle, a quarter as wide as the picture.
    run(f, &["-f", "lavfi", "-i", "color=c=black:s=320x240,drawbox=x=120:y=90:w=80:h=60:color=white:t=fill", "-frames:v", "1", &bench.path("box.png")]);
    // Red on the left, blue on the right.
    run(f, &["-f", "lavfi", "-i", "color=c=red:s=320x240,drawbox=x=160:y=0:w=160:h=240:color=blue:t=fill", "-frames:v", "1", &bench.path("halves.png")]);
    let mut zoom = clip(ClipKind::Image, bench.path("box.png"), 0, 2000);
    zoom.motion = Some(Motion { from: View::default(), to: View { zoom: 2.5, x: 0.5, y: 0.5 } });
    let mut pan = clip(ClipKind::Image, bench.path("halves.png"), 0, 2000);
    pan.motion = Some(Motion { from: View { zoom: 2.0, x: 0.25, y: 0.5 }, to: View { zoom: 2.0, x: 0.75, y: 0.5 } });
    let project = EditProject {
        name: "Motion".into(),
        clips: vec![zoom, pan],
        export: ExportSettings { size: 240, fps: 25, format: ExportFormat::Mp4 },
        ..Default::default()
    };
    let out = bench.engine.render_edit(project.clone(), |_| {}).await.expect("rendered");
    // A quarter of the way across: outside the box at first, inside it once closer.
    let [r, g, b] = bench.colour_at(&out, "0", 0.25, 0.5);
    assert!(r < 40 && g < 40 && b < 40, "black at first: {r} {g} {b}");
    let [r, g, b] = bench.colour_at(&out, "1.9", 0.25, 0.5);
    assert!(r > 200 && g > 200 && b > 200, "white once closer: {r} {g} {b}");
    // The middle of the frame shows the left half, then the right.
    assert!(is_red(bench.middle_colour(&out, "2.05")), "{:?}", bench.middle_colour(&out, "2.05"));
    assert!(is_blue(bench.middle_colour(&out, "3.9")), "{:?}", bench.middle_colour(&out, "3.9"));

    let mut too_close = project;
    too_close.clips[0].motion = Some(Motion { from: View::default(), to: View { zoom: 9.0, x: 0.5, y: 0.5 } });
    assert!(bench.engine.render_edit(too_close, |_| {}).await.unwrap_err().contains("zoom"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clip_plays_backwards_and_a_moment_is_held_still() {
    let Some(bench) = Bench::new("reverse") else { return };
    // A second of red with a tone, then a second of blue in silence.
    run(
        &bench.ffmpeg,
        &[
            "-f", "lavfi", "-i", "color=c=red:s=160x120:rate=25:duration=1,format=yuv420p[a];color=c=blue:s=160x120:rate=25:duration=1,format=yuv420p[b];[a][b]concat=n=2",
            "-f", "lavfi", "-i", "sine=frequency=500:duration=1,apad=whole_dur=2",
            "-c:a", "aac", "-shortest", &bench.path("redblue.mp4"),
        ],
    );
    let mut back = clip(ClipKind::File, bench.path("redblue.mp4"), 0, 2000);
    back.reverse = true;
    // Held on the blue, half a second into it, for a second.
    let mut held = clip(ClipKind::File, bench.path("redblue.mp4"), 1500, 2500);
    held.freeze = true;
    // A frozen clip ignores its speed: it lasts as long as it is asked to.
    held.speed = 2.0;
    let project = EditProject {
        name: "Backwards".into(),
        clips: vec![back, held],
        export: ExportSettings { size: 144, fps: 25, format: ExportFormat::Mp4 },
        ..Default::default()
    };
    assert_eq!(project.length(), 3.0);
    let out = bench.engine.render_edit(project.clone(), |_| {}).await.expect("rendered");
    let length = bench.engine.edit_media(&out.to_string_lossy()).await.unwrap().duration_ms.unwrap();
    assert!((2900..=3100).contains(&length), "{length} ms");
    assert!(is_blue(bench.middle_colour(&out, "0.3")), "blue first: {:?}", bench.middle_colour(&out, "0.3"));
    assert!(is_red(bench.middle_colour(&out, "1.6")), "then red: {:?}", bench.middle_colour(&out, "1.6"));
    assert!(is_blue(bench.middle_colour(&out, "2.2")), "held blue: {:?}", bench.middle_colour(&out, "2.2"));
    assert!(is_blue(bench.middle_colour(&out, "2.9")), "still blue: {:?}", bench.middle_colour(&out, "2.9"));
    // The tone comes after the silence now, and the held moment is silent.
    assert!(bench.loudness(&out, "0.1", "0.7") < -60.0);
    assert!(bench.loudness(&out, "1.15", "0.7") > -25.0);
    assert!(bench.loudness(&out, "2.1", "0.8") < -60.0);

    let mut too_long = project;
    too_long.clips[0].end_ms = 12_000;
    assert!(bench.engine.render_edit(too_long, |_| {}).await.unwrap_err().contains("backwards"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_plays_in_a_box_over_the_video_with_its_sound() {
    let Some(bench) = Bench::new("pip") else { return };
    let f = &bench.ffmpeg;
    run(f, &["-f", "lavfi", "-i", "color=c=blue:s=320x240:rate=25:duration=3", "-pix_fmt", "yuv420p", &bench.path("blue.mp4")]);
    run(f, &["-f", "lavfi", "-i", "color=c=red:s=160x120:rate=25:duration=4", "-f", "lavfi", "-i", "sine=frequency=660:duration=4", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", &bench.path("talk.mp4")]);
    let project = EditProject {
        name: "Box".into(),
        clips: vec![clip(ClipKind::File, bench.path("blue.mp4"), 0, 3000)],
        overlays: vec![VideoLayer {
            kind: ClipKind::File,
            source: bench.path("talk.mp4"),
            from_ms: 1000,
            start_ms: 1000,
            end_ms: 2500,
            x: 0.5,
            y: 0.5,
            width: 0.5,
            volume: 1.0,
            muted: false,
            border: true,
        }],
        export: ExportSettings { size: 240, fps: 25, format: ExportFormat::Mp4 },
        ..Default::default()
    };
    let out = bench.engine.render_edit(project.clone(), |_| {}).await.expect("rendered");
    assert!(is_blue(bench.middle_colour(&out, "0.5")), "{:?}", bench.middle_colour(&out, "0.5"));
    assert!(is_red(bench.middle_colour(&out, "1.5")), "{:?}", bench.middle_colour(&out, "1.5"));
    // Outside the box the video shows as it is.
    assert!(is_blue(bench.colour_at(&out, "1.5", 0.1, 0.1)));
    assert!(is_blue(bench.middle_colour(&out, "2.8")), "{:?}", bench.middle_colour(&out, "2.8"));
    assert!(bench.loudness(&out, "0", "0.9") < -60.0);
    assert!(bench.loudness(&out, "1.2", "1.0") > -25.0);
    assert!(bench.loudness(&out, "2.6", "0.35") < -60.0);

    // Its sound alone, for an .mp3.
    let mut sound = project;
    sound.export.format = ExportFormat::Mp3;
    let out = bench.engine.render_edit(sound, |_| {}).await.expect("rendered");
    assert!(bench.loudness(&out, "1.2", "1.0") > -25.0);
}

#[tokio::test]
async fn a_project_is_saved_listed_opened_and_deleted() {
    let dir = std::env::temp_dir().join(format!("rushdownload-edit-saved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let engine = Engine::with_secrets(dir.join("state"), Settings::new(dir.join("out")), Arc::new(MemoryStore::default())).unwrap();
    let projects = dir.join("Projects");
    assert!(engine.saved_edits(&projects).is_empty());
    let doc = serde_json::json!({ "items": [{ "id": "a", "title": "First" }] });
    engine.save_edit(&projects, "Trip: day 1", &doc).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    engine.save_edit(&projects, "Second", &serde_json::json!({ "items": [] })).unwrap();
    let names: Vec<String> = engine.saved_edits(&projects).into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Second", "Trip: day 1"]);
    assert_eq!(engine.open_edit(&projects, "Trip: day 1").unwrap(), doc);
    // Saved again under the same name, it replaces the one before.
    engine.save_edit(&projects, "Trip: day 1", &serde_json::json!({ "items": [] })).unwrap();
    assert_eq!(engine.saved_edits(&projects).len(), 2);
    assert_eq!(engine.open_edit(&projects, "Trip: day 1").unwrap()["items"], serde_json::json!([]));
    assert!(engine.save_edit(&projects, "  ", &doc).is_err());
    engine.delete_edit(&projects, "Second").unwrap();
    assert!(engine.open_edit(&projects, "Second").is_err());
    assert_eq!(engine.saved_edits(&projects).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_voice_over_is_kept_as_a_file_players_can_seek_in() {
    let Some(bench) = Bench::new("voice") else { return };
    // What a window records: Opus in WebM.
    run(&bench.ffmpeg, &["-f", "lavfi", "-i", "sine=frequency=300:duration=2", "-c:a", "libopus", "-f", "webm", &bench.path("recorded.webm")]);
    let recorded = std::fs::read(bench.path("recorded.webm")).unwrap();
    let dir = bench.dir.join("Voice-overs");
    let voice = bench.engine.save_voice(&recorded, &dir).await.expect("kept");
    assert_eq!(Path::new(&voice.path), dir.join("Voice-over.m4a"));
    assert_eq!((voice.kind, voice.has_audio), (ClipKind::Sound, true));
    assert!(voice.duration_ms.is_some_and(|d| (1900..=2150).contains(&d)), "{:?}", voice.duration_ms);
    assert!(voice.stream.is_some());
    let again = bench.engine.save_voice(&recorded, &dir).await.unwrap();
    assert_eq!(Path::new(&again.path), dir.join("Voice-over (2).m4a"));
    assert!(bench.engine.save_voice(&[], &dir).await.is_err());
    assert!(bench.engine.save_voice(b"not a recording", &dir).await.is_err());
    let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left.len(), 2, "{left:?}");
}

//! The editor's projects: several clips, from video links and from files on
//! this computer, each trimmed, sped up or slowed, turned and coloured,
//! joined straight or by a transition, with text and pictures laid over the
//! whole and music or a voice-over under it, rendered by FFmpeg into one file.
//!
//! A project is data (`EditProject`), sent whole by the interface each time
//! it is rendered. The interface plays it as closely as a web page can (the
//! looks below are CSS filter functions there, worked out here the same way
//! so the two agree); the finished file is FFmpeg's, from one filter graph
//! built here (`plan`). A video from a link is never downloaded whole:
//! FFmpeg reads only the parts the project uses straight from the site's
//! stream, preferring one served in pieces (HLS), as the clip download does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::media::{command, find_tool, OutputLines};
use crate::Inner;

fn one() -> f64 {
    1.0
}
fn half() -> f64 {
    0.5
}

/// Where a clip's picture comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind {
    /// A video page, read through yt-dlp.
    Link,
    /// A video file on this computer.
    File,
    /// A picture on this computer, shown for as long as the clip lasts.
    Image,
    /// A file with sound and no picture (music, a voice-over). It goes under
    /// the video as a sound track, never on the timeline as a clip.
    Sound,
}

/// One clip of a project, in the order it plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditClip {
    pub kind: ClipKind,
    /// The video page's link, or the file's path.
    pub source: String,
    /// The part of the source used, in thousandths of a second from its
    /// start. A picture uses 0 to its length on screen.
    pub start_ms: u64,
    pub end_ms: u64,
    /// 0.25 to 4; the sound keeps its pitch. A picture ignores it.
    #[serde(default = "one")]
    pub speed: f64,
    /// 0 to 2, 1 as it was.
    #[serde(default = "one")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    /// Quarter turns clockwise: 0, 90, 180 or 270.
    #[serde(default)]
    pub rotate: u16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
    #[serde(default)]
    pub look: Look,
    /// How this clip gives way to the next one; none cuts straight to it.
    #[serde(default)]
    pub transition: Option<Transition>,
    /// A slow zoom or pan across the clip ("Ken Burns"), from one view to another.
    #[serde(default)]
    pub motion: Option<Motion>,
    /// Plays backwards, sound and all. At most `REVERSE_LONGEST` long: FFmpeg
    /// holds every frame of a reversed clip in memory to play it back.
    #[serde(default)]
    pub reverse: bool,
    /// Holds the picture at `start_ms` still until `end_ms`, without sound.
    #[serde(default)]
    pub freeze: bool,
}

/// What part of the frame shows: `zoom` times closer, centred on `x`, `y`
/// (shares of the frame's width and height), kept inside the frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    #[serde(default = "one")]
    pub zoom: f64,
    #[serde(default = "half")]
    pub x: f64,
    #[serde(default = "half")]
    pub y: f64,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, x: 0.5, y: 0.5 }
    }
}

/// A clip moving from one view to another over its whole length, easing in
/// and out. The interface draws it the same way (`viewAt` in src/editing.ts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    pub from: View,
    pub to: View,
}

/// The closest a view goes.
const ZOOM_MOST: f64 = 4.0;
/// The longest a reversed clip lasts, in seconds.
pub const REVERSE_LONGEST: f64 = 10.0;

/// A video over the video for a while (picture-in-picture): a part of a
/// link or a file, in a box of its own, its sound mixed in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoLayer {
    /// `Link` or `File`.
    pub kind: ClipKind,
    pub source: String,
    /// Where in the source it starts playing from.
    #[serde(default)]
    pub from_ms: u64,
    /// When it shows, as moments of the finished video.
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default = "half")]
    pub x: f64,
    #[serde(default = "half")]
    pub y: f64,
    /// Its width as a share of the frame's; its height follows.
    #[serde(default = "third")]
    pub width: f64,
    #[serde(default = "one")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    /// A thin white frame around it.
    #[serde(default)]
    pub border: bool,
}

impl VideoLayer {
    fn span(&self) -> f64 {
        self.end_ms.saturating_sub(self.start_ms) as f64 / 1000.0
    }

    /// The part of its source it plays, as a clip, so it is read as clips are.
    fn as_clip(&self) -> EditClip {
        EditClip {
            kind: self.kind,
            source: self.source.clone(),
            start_ms: self.from_ms,
            end_ms: self.from_ms + self.end_ms.saturating_sub(self.start_ms),
            speed: 1.0,
            volume: self.volume,
            muted: self.muted,
            rotate: 0,
            flip_h: false,
            flip_v: false,
            look: Look::default(),
            transition: None,
            motion: None,
            reverse: false,
            freeze: false,
        }
    }
}

/// The frame of a picture-in-picture's border, as a share of the frame's shorter side.
const BORDER: f64 = 0.006;

/// A clip giving way to the next one over a while: the two overlap, so
/// the finished video is that much shorter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// One of `TRANSITIONS`.
    pub kind: String,
    /// How long the two overlap; it is shortened to half of the shorter clip.
    pub ms: u64,
}

/// The transitions offered, by the names the interface uses. Each is one of
/// FFmpeg's xfade transitions (`xfade_name`), which the interface draws the
/// same way while the video plays.
pub const TRANSITIONS: [&str; 10] = ["fade", "black", "white", "wipeleft", "wiperight", "slideleft", "slideright", "slideup", "circle", "zoom"];

fn xfade_name(kind: &str) -> &'static str {
    match kind {
        "black" => "fadeblack",
        "white" => "fadewhite",
        "wipeleft" => "wipeleft",
        "wiperight" => "wiperight",
        "slideleft" => "slideleft",
        "slideright" => "slideright",
        "slideup" => "slideup",
        "circle" => "circleopen",
        "zoom" => "zoomin",
        _ => "fade",
    }
}

/// The shortest and longest a transition lasts, in thousandths of a second.
const TRANSITION_MS: std::ops::RangeInclusive<u64> = 100..=3000;

/// A sound file under the video: music, or a voice-over recorded here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundLayer {
    /// The file's path; a video file gives its sound.
    pub path: String,
    /// When it plays, as moments of the finished video.
    pub start_ms: u64,
    pub end_ms: u64,
    /// Where in the file it starts playing from.
    #[serde(default)]
    pub from_ms: u64,
    /// 0 to 2, 1 as it was.
    #[serde(default = "one")]
    pub volume: f64,
    /// How long it takes to rise from silence, and to fall back to it.
    #[serde(default)]
    pub fade_in_ms: u64,
    #[serde(default)]
    pub fade_out_ms: u64,
}

impl SoundLayer {
    fn span(&self) -> f64 {
        self.end_ms.saturating_sub(self.start_ms) as f64 / 1000.0
    }
}

/// The longest a fade, of a sound or of the whole video, lasts.
const FADE_LONGEST_MS: u64 = 10_000;

/// A clip's colour: a named filter, then the four adjustments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    /// One of `FILTERS`, or empty for none.
    #[serde(default)]
    pub filter: String,
    /// Multipliers, 1 as it was (CSS's brightness(), contrast(), saturate()).
    #[serde(default = "one")]
    pub brightness: f64,
    #[serde(default = "one")]
    pub contrast: f64,
    #[serde(default = "one")]
    pub saturation: f64,
    /// -1 to 1: red raised and blue lowered by this share, or the other way.
    #[serde(default)]
    pub warmth: f64,
}

impl Default for Look {
    fn default() -> Self {
        Look { filter: String::new(), brightness: 1.0, contrast: 1.0, saturation: 1.0, warmth: 0.0 }
    }
}

fn text_size() -> f64 {
    0.07
}
fn white() -> String {
    "#ffffff".into()
}
fn sans() -> String {
    "sans".into()
}

/// Words over the video, from one moment of the finished video to another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextLayer {
    /// Lines are kept; each is centred on its own.
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// The middle of the text, as shares of the frame's width and height.
    #[serde(default = "half")]
    pub x: f64,
    #[serde(default = "half")]
    pub y: f64,
    /// The letters' size as a share of the frame's height.
    #[serde(default = "text_size")]
    pub size: f64,
    /// "#rrggbb".
    #[serde(default = "white")]
    pub color: String,
    /// A solid band behind each line, "#rrggbb"; none gives the letters a soft shadow.
    #[serde(default)]
    pub background: Option<String>,
    /// "sans", "serif", "mono", "display" or "script".
    #[serde(default = "sans")]
    pub font: String,
    #[serde(default)]
    pub bold: bool,
    /// Fades in and out instead of appearing at once.
    #[serde(default)]
    pub fade: bool,
}

fn third() -> f64 {
    0.3
}

/// A picture (a sticker, a logo) over the video for a while.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageLayer {
    pub path: String,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default = "half")]
    pub x: f64,
    #[serde(default = "half")]
    pub y: f64,
    /// Its width as a share of the frame's; its height follows.
    #[serde(default = "third")]
    pub width: f64,
    #[serde(default = "one")]
    pub opacity: f64,
}

/// How a clip of another shape fills the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// All of it, with bands of the background colour beside it.
    #[default]
    Fit,
    /// The whole frame, cutting off what spills over.
    Fill,
    /// All of it, over a blurred copy of itself that fills the frame.
    Blur,
}

fn source_aspect() -> String {
    "source".into()
}
fn black() -> String {
    "#000000".into()
}

/// The frame's shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    /// "9:16", "1:1", "4:5", "16:9", or "source" for the first clip's own.
    #[serde(default = "source_aspect")]
    pub aspect: String,
    #[serde(default)]
    pub fit: Fit,
    #[serde(default = "black")]
    pub background: String,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas { aspect: source_aspect(), fit: Fit::Fit, background: black() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// H.264 and AAC, which everything plays.
    #[default]
    Mp4,
    /// The sound alone.
    Mp3,
}

fn export_size() -> u32 {
    1080
}
fn export_fps() -> u32 {
    30
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportSettings {
    /// The frame's shorter side in pixels: 480, 720, 1080, 1440 or 2160.
    #[serde(default = "export_size")]
    pub size: u32,
    #[serde(default = "export_fps")]
    pub fps: u32,
    #[serde(default)]
    pub format: ExportFormat,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings { size: export_size(), fps: export_fps(), format: ExportFormat::Mp4 }
    }
}

/// An edit, as the interface describes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EditProject {
    /// The finished file's name, without its extension.
    #[serde(default)]
    pub name: String,
    pub clips: Vec<EditClip>,
    #[serde(default)]
    pub texts: Vec<TextLayer>,
    #[serde(default)]
    pub images: Vec<ImageLayer>,
    /// Music and voice-overs, mixed with the clips' own sound.
    #[serde(default)]
    pub sounds: Vec<SoundLayer>,
    /// Videos over the video (picture-in-picture), under the stickers and text.
    #[serde(default)]
    pub overlays: Vec<VideoLayer>,
    #[serde(default)]
    pub canvas: Canvas,
    #[serde(default)]
    pub export: ExportSettings,
    /// The whole video rises from black and silence at its start, and falls
    /// back to them at its end, over this long; 0 for not at all.
    #[serde(default)]
    pub fade_in_ms: u64,
    #[serde(default)]
    pub fade_out_ms: u64,
}

/// The shortest clip, in thousandths of a second.
const SHORTEST_MS: u64 = 100;
/// The longest finished video: three hours.
const LONGEST: f64 = 3.0 * 3600.0;

fn is_colour(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl EditClip {
    /// The source's seconds this clip uses.
    fn span(&self) -> f64 {
        self.end_ms.saturating_sub(self.start_ms) as f64 / 1000.0
    }

    fn speed(&self) -> f64 {
        if self.kind == ClipKind::Image || self.freeze {
            1.0
        } else {
            self.speed
        }
    }

    /// How long it lasts in the finished video, in seconds.
    pub fn length(&self) -> f64 {
        self.span() / self.speed()
    }
}

impl EditProject {
    /// How long each clip overlaps the next by its transition, in seconds:
    /// as asked, but at most half of either clip, so a clip's transition in
    /// and its transition out never overlap each other. The last is 0.
    /// The interface works the same out (`overlaps` in src/editing.ts).
    pub fn overlaps(&self) -> Vec<f64> {
        let clips = &self.clips;
        (0..clips.len())
            .map(|i| match (&clips[i].transition, clips.get(i + 1)) {
                (Some(t), Some(next)) if TRANSITIONS.contains(&t.kind.as_str()) => {
                    let asked = t.ms.clamp(*TRANSITION_MS.start(), *TRANSITION_MS.end()) as f64 / 1000.0;
                    // To a thousandth, as the interface keeps it.
                    (asked.min(clips[i].length() / 2.0).min(next.length() / 2.0) * 1000.0).floor() / 1000.0
                }
                _ => 0.0,
            })
            .collect()
    }

    /// How long the finished video is, in seconds.
    pub fn length(&self) -> f64 {
        self.clips.iter().map(EditClip::length).sum::<f64>() - self.overlaps().iter().sum::<f64>()
    }

    /// Why this project cannot be rendered, if it cannot.
    pub fn problem(&self) -> Option<String> {
        if self.clips.is_empty() {
            return Some("Add a clip to the timeline first".into());
        }
        for (i, clip) in self.clips.iter().enumerate() {
            let n = i + 1;
            if clip.source.trim().is_empty() {
                return Some(format!("Clip {n} has no video"));
            }
            if clip.kind == ClipKind::Sound {
                return Some(format!("Clip {n} is a sound file: it goes on the sound track"));
            }
            if clip.transition.as_ref().is_some_and(|t| !TRANSITIONS.contains(&t.kind.as_str())) {
                return Some(format!("Clip {n} has a transition this app does not know"));
            }
            if clip.end_ms < clip.start_ms + SHORTEST_MS {
                return Some(format!("Clip {n} is too short"));
            }
            if !(0.25..=4.0).contains(&clip.speed) {
                return Some(format!("Clip {n}'s speed has to be between 0.25× and 4×"));
            }
            if !(0.0..=2.0).contains(&clip.volume) {
                return Some(format!("Clip {n}'s volume has to be between 0% and 200%"));
            }
            if ![0, 90, 180, 270].contains(&clip.rotate) {
                return Some(format!("Clip {n} can only be turned by quarter turns"));
            }
            let look = &clip.look;
            if !look.filter.is_empty() && !FILTERS.contains(&look.filter.as_str()) {
                return Some(format!("Clip {n} has a filter this app does not know"));
            }
            if [look.brightness, look.contrast, look.saturation].iter().any(|v| !(0.0..=3.0).contains(v)) || !(-1.0..=1.0).contains(&look.warmth) {
                return Some(format!("Clip {n}'s adjustments are out of range"));
            }
            if let Some(motion) = &clip.motion {
                if [motion.from, motion.to].iter().any(|v| !(1.0..=ZOOM_MOST).contains(&v.zoom) || !(0.0..=1.0).contains(&v.x) || !(0.0..=1.0).contains(&v.y)) {
                    return Some(format!("Clip {n}'s zoom is out of range"));
                }
            }
            if clip.reverse && !clip.freeze && clip.length() > REVERSE_LONGEST + 1e-6 {
                return Some(format!("Clip {n} is too long to play backwards: at most {} seconds", REVERSE_LONGEST));
            }
        }
        let length = self.length();
        if length > LONGEST {
            return Some("The video would be longer than three hours".into());
        }
        let total_ms = (length * 1000.0).round() as u64;
        for (i, text) in self.texts.iter().enumerate() {
            let n = i + 1;
            if text.text.trim().is_empty() {
                return Some(format!("Text {n} is empty"));
            }
            if text.end_ms <= text.start_ms || text.start_ms >= total_ms {
                return Some(format!("Text {n} is not on screen at any moment of the video"));
            }
            if !is_colour(&text.color) || text.background.as_deref().is_some_and(|b| !is_colour(b)) {
                return Some(format!("Text {n} has a colour that is not #rrggbb"));
            }
            if !(0.01..=0.5).contains(&text.size) {
                return Some(format!("Text {n}'s size is out of range"));
            }
        }
        for (i, image) in self.images.iter().enumerate() {
            let n = i + 1;
            if image.path.trim().is_empty() {
                return Some(format!("Sticker {n} has no picture"));
            }
            if image.end_ms <= image.start_ms || image.start_ms >= total_ms {
                return Some(format!("Sticker {n} is not on screen at any moment of the video"));
            }
            if !(0.01..=2.0).contains(&image.width) || !(0.0..=1.0).contains(&image.opacity) {
                return Some(format!("Sticker {n}'s size or opacity is out of range"));
            }
        }
        for (i, sound) in self.sounds.iter().enumerate() {
            let n = i + 1;
            if sound.path.trim().is_empty() {
                return Some(format!("Sound {n} has no file"));
            }
            if sound.end_ms < sound.start_ms + SHORTEST_MS || sound.start_ms >= total_ms {
                return Some(format!("Sound {n} does not play at any moment of the video"));
            }
            if !(0.0..=2.0).contains(&sound.volume) {
                return Some(format!("Sound {n}'s volume has to be between 0% and 200%"));
            }
            if sound.fade_in_ms > FADE_LONGEST_MS || sound.fade_out_ms > FADE_LONGEST_MS {
                return Some(format!("Sound {n}'s fades are longer than ten seconds"));
            }
        }
        for (i, overlay) in self.overlays.iter().enumerate() {
            let n = i + 1;
            if overlay.source.trim().is_empty() || !matches!(overlay.kind, ClipKind::Link | ClipKind::File) {
                return Some(format!("Picture-in-picture {n} has no video"));
            }
            if overlay.end_ms < overlay.start_ms + SHORTEST_MS || overlay.start_ms >= total_ms {
                return Some(format!("Picture-in-picture {n} is not on screen at any moment of the video"));
            }
            if !(0.05..=1.0).contains(&overlay.width) || !(0.0..=2.0).contains(&overlay.volume) {
                return Some(format!("Picture-in-picture {n}'s size or volume is out of range"));
            }
        }
        if self.fade_in_ms > FADE_LONGEST_MS || self.fade_out_ms > FADE_LONGEST_MS {
            return Some("The video's fades are longer than ten seconds".into());
        }
        if !is_colour(&self.canvas.background) {
            return Some("The background colour is not #rrggbb".into());
        }
        if !["source", "9:16", "1:1", "4:5", "16:9"].contains(&self.canvas.aspect.as_str()) {
            return Some("The frame's shape is not one this app knows".into());
        }
        if !(144..=2160).contains(&self.export.size) || !(1..=60).contains(&self.export.fps) {
            return Some("The export size or frame rate is out of range".into());
        }
        None
    }
}

// ---------- looks ----------

/// One step of a look: CSS's filter functions, which the interface uses to
/// show it, and warmth, which it shows through an SVG colour matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
    Brightness(f64),
    Contrast(f64),
    Saturate(f64),
    Sepia(f64),
    Grayscale(f64),
    Warmth(f64),
}

/// The filters offered by name. The interface keeps the same steps
/// (`FILTERS` in src/editing.ts) to show them while the video plays.
pub const FILTERS: [&str; 8] = ["vivid", "warm", "cool", "mono", "noir", "vintage", "fade", "drama"];

fn preset(name: &str) -> Vec<Op> {
    use Op::*;
    match name {
        "vivid" => vec![Contrast(1.1), Saturate(1.4)],
        "warm" => vec![Sepia(0.2), Saturate(1.2), Warmth(0.08)],
        "cool" => vec![Warmth(-0.1), Contrast(1.05), Saturate(0.95)],
        "mono" => vec![Grayscale(1.0), Contrast(1.1)],
        "noir" => vec![Grayscale(1.0), Contrast(1.45), Brightness(0.9)],
        "vintage" => vec![Sepia(0.45), Contrast(0.9), Saturate(0.85), Brightness(1.05)],
        "fade" => vec![Contrast(0.8), Brightness(1.1), Saturate(0.75)],
        "drama" => vec![Contrast(1.3), Saturate(0.8), Brightness(0.95)],
        _ => vec![],
    }
}

impl Look {
    /// The steps, in the order they are applied: the filter, then the adjustments.
    pub(crate) fn ops(&self) -> Vec<Op> {
        let mut ops = preset(&self.filter);
        let changed = |v: f64, at: f64| (v - at).abs() > 1e-6;
        if changed(self.brightness, 1.0) {
            ops.push(Op::Brightness(self.brightness));
        }
        if changed(self.contrast, 1.0) {
            ops.push(Op::Contrast(self.contrast));
        }
        if changed(self.saturation, 1.0) {
            ops.push(Op::Saturate(self.saturation));
        }
        if changed(self.warmth, 0.0) {
            ops.push(Op::Warmth(self.warmth));
        }
        ops
    }
}

/// A step that mixes the three colours, as a 3×3 matrix by rows (the
/// Filter Effects spec's matrices for the CSS functions).
pub(crate) fn matrix(op: Op) -> Option<[f64; 9]> {
    Some(match op {
        Op::Saturate(s) => [
            0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s,
            0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s,
            0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s,
        ],
        Op::Grayscale(a) => {
            let k = 1.0 - a.clamp(0.0, 1.0);
            [
                0.2126 + 0.7874 * k, 0.7152 - 0.7152 * k, 0.0722 - 0.0722 * k,
                0.2126 - 0.2126 * k, 0.7152 + 0.2848 * k, 0.0722 - 0.0722 * k,
                0.2126 - 0.2126 * k, 0.7152 - 0.7152 * k, 0.0722 + 0.9278 * k,
            ]
        }
        Op::Sepia(a) => {
            let k = 1.0 - a.clamp(0.0, 1.0);
            [
                0.393 + 0.607 * k, 0.769 - 0.769 * k, 0.189 - 0.189 * k,
                0.349 - 0.349 * k, 0.686 + 0.314 * k, 0.168 - 0.168 * k,
                0.272 - 0.272 * k, 0.534 - 0.534 * k, 0.131 + 0.869 * k,
            ]
        }
        Op::Warmth(t) => [1.0 + t, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0 - t],
        Op::Brightness(_) | Op::Contrast(_) => return None,
    })
}

/// A number as FFmpeg is given it: at most four decimals, no trailing zeros.
fn num(value: f64) -> String {
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// One step as an FFmpeg filter.
pub(crate) fn op_filter(op: Op) -> String {
    let each = |expr: String| format!("lutrgb=r='{expr}':g='{expr}':b='{expr}'");
    match op {
        Op::Brightness(b) => each(format!("clip(val*{},0,255)", num(b))),
        Op::Contrast(c) => each(format!("clip((val-127.5)*{}+127.5,0,255)", num(c))),
        other => {
            let m = matrix(other).expect("a mixing step");
            let names = ["rr", "rg", "rb", "gr", "gg", "gb", "br", "bg", "bb"];
            let pairs: Vec<String> = names.iter().zip(m).map(|(name, v)| format!("{name}={}", num(v))).collect();
            format!("colorchannelmixer={}", pairs.join(":"))
        }
    }
}

// ---------- the frame ----------

/// The frame's width and height: the shape asked for, its shorter side
/// `short` pixels. `first`: the first clip's picture size, turned as it plays.
pub(crate) fn frame(aspect: &str, short: u32, first: Option<(u32, u32)>) -> (u32, u32) {
    let ratio = match aspect {
        "9:16" => 9.0 / 16.0,
        "1:1" => 1.0,
        "4:5" => 0.8,
        "16:9" => 16.0 / 9.0,
        _ => first.filter(|(w, h)| *w > 0 && *h > 0).map_or(16.0 / 9.0, |(w, h)| w as f64 / h as f64),
    };
    let even = |v: f64| ((v / 2.0).round() as u32).max(1) * 2;
    let short = short as f64;
    if ratio >= 1.0 {
        (even(short * ratio), even(short))
    } else {
        (even(short), even(short / ratio))
    }
}

// ---------- what FFmpeg reads ----------

/// One input FFmpeg reads: the options that go before its `-i`, and what it reads.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Input {
    pub before: Vec<String>,
    pub target: String,
}

/// A clip as FFmpeg is to read it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Source {
    pub inputs: Vec<Input>,
    /// Which of `inputs` holds the picture, and which the sound.
    pub video: Option<usize>,
    pub audio: Option<usize>,
    /// The picture's size, as it plays before being turned.
    pub size: Option<(u32, u32)>,
}

fn seconds(ms: u64) -> String {
    num(ms as f64 / 1000.0)
}

/// The options that read a picture file as a still video of `length` seconds.
fn still(fps: u32, length: f64) -> Vec<String> {
    ["-f", "image2", "-pattern_type", "none", "-loop", "1", "-framerate"]
        .iter()
        .map(|s| s.to_string())
        .chain([fps.to_string(), "-t".into(), num(length)])
        .collect()
}

/// How much of its source a clip reads, in seconds: a held picture needs
/// only its first moment.
fn read_span(clip: &EditClip) -> f64 {
    if clip.freeze {
        clip.span().min(1.0)
    } else {
        clip.span()
    }
}

/// A file of the user's, from one moment to another.
fn file_source(clip: &EditClip, probed: &Probed, fps: u32) -> Source {
    if clip.kind == ClipKind::Image {
        return Source {
            inputs: vec![Input { before: still(fps, clip.span()), target: clip.source.clone() }],
            video: Some(0),
            audio: None,
            size: probed.size,
        };
    }
    let before = vec!["-ss".into(), seconds(clip.start_ms), "-t".into(), num(read_span(clip))];
    Source {
        inputs: vec![Input { before, target: clip.source.clone() }],
        video: probed.has_video.then_some(0),
        audio: probed.has_audio.then_some(0),
        size: probed.size,
    }
}

fn text<'a>(format: &'a Value, key: &str) -> Option<&'a str> {
    format.get(key).and_then(|v| v.as_str()).filter(|v| !v.is_empty())
}

/// A stream FFmpeg can read by itself: a plain file, or one served in pieces.
fn readable(format: &Value) -> bool {
    matches!(text(format, "protocol"), Some("https" | "http" | "m3u8" | "m3u8_native"))
        && text(format, "url").is_some_and(|u| u.starts_with("http"))
        && text(format, "ext") != Some("mhtml")
}

fn served_in_pieces(format: &Value) -> bool {
    text(format, "protocol").is_some_and(|p| p.starts_with("m3u8"))
}

/// The picture's shorter side.
fn short_side(format: &Value) -> u64 {
    let get = |key: &str| format.get(key).and_then(|v| v.as_u64());
    match (get("width"), get("height")) {
        (Some(w), Some(h)) => w.min(h),
        (None, Some(h)) => h,
        _ => 0,
    }
}

fn rate(format: &Value) -> i64 {
    format.get("tbr").or_else(|| format.get("abr")).and_then(|r| r.as_f64()).unwrap_or(0.0) as i64
}

/// The streams of a video page to render from: the smallest picture at
/// least `short` pixels on its shorter side (else the largest there is),
/// and its sound where the picture's stream has none.
pub(crate) fn pick_streams(answer: &Value, short: u32) -> Option<(&Value, Option<&Value>)> {
    let formats: Vec<&Value> = match answer.get("formats").and_then(|f| f.as_array()) {
        Some(formats) if !formats.is_empty() => formats.iter().collect(),
        _ => vec![answer],
    };
    let picture = formats
        .iter()
        .copied()
        .filter(|f| readable(f) && text(f, "vcodec") != Some("none"))
        .max_by_key(|f| {
            let side = short_side(f) as i64;
            let enough = side >= short as i64;
            let avc = text(f, "vcodec").is_some_and(|c| c.starts_with("avc") || c.starts_with("h264"));
            // Served in pieces first: a site such as YouTube slows a plain file read in one go.
            (enough, if enough { -side } else { side }, served_in_pieces(f), avc, rate(f))
        })?;
    if text(picture, "acodec") != Some("none") {
        return Some((picture, None));
    }
    let sound = formats
        .iter()
        .copied()
        .filter(|f| readable(f) && text(f, "acodec").is_some_and(|a| a != "none"))
        .max_by_key(|f| {
            (
                text(f, "vcodec") == Some("none"),
                // the language the video is spoken in, not a dubbed one
                f.get("language_preference").and_then(|p| p.as_i64()).unwrap_or(-1),
                text(f, "ext") == Some("m4a"),
                rate(f),
            )
        });
    Some((picture, sound))
}

/// The options that read a site's stream from one moment for a while.
fn stream_input(format: &Value, clip: &EditClip) -> Input {
    let mut before: Vec<String> = Vec::new();
    if let Some(headers) = format.get("http_headers").and_then(|h| h.as_object()) {
        let all: String = headers
            .iter()
            .filter_map(|(k, v)| Some(format!("{k}: {}\r\n", v.as_str()?)))
            .collect();
        if !all.is_empty() {
            before.extend(["-headers".into(), all]);
        }
    }
    before.extend(["-reconnect".into(), "1".into()]);
    before.extend(["-ss".into(), seconds(clip.start_ms), "-t".into(), num(read_span(clip))]);
    Input { before, target: text(format, "url").unwrap_or_default().to_string() }
}

fn link_source(answer: &Value, clip: &EditClip, short: u32) -> Result<Source, String> {
    let (picture, sound) = pick_streams(answer, short).ok_or("this site serves no stream FFmpeg can read")?;
    let size = |f: &Value| Some((f.get("width")?.as_u64()? as u32, f.get("height")?.as_u64()? as u32));
    let mut inputs = vec![stream_input(picture, clip)];
    let audio = match sound {
        Some(sound) => {
            inputs.push(stream_input(sound, clip));
            Some(1)
        }
        None if text(picture, "acodec") == Some("none") => None,
        None => Some(0),
    };
    Ok(Source { inputs, video: Some(0), audio, size: size(picture) })
}

// ---------- the filter graph ----------

/// Everything FFmpeg is told for one render, short of the file it writes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    pub args: Vec<String>,
    /// Files FFmpeg reads from its working folder: each line of text, by name.
    pub texts: Vec<(String, String)>,
    /// Fonts copied there, by name, from where they are.
    pub fonts: Vec<(String, PathBuf)>,
    pub size: (u32, u32),
    pub length: f64,
}

/// FFmpeg's "0xrrggbb" for "#rrggbb".
fn hex(colour: &str) -> String {
    format!("0x{}", colour.trim_start_matches('#'))
}

/// The tempo steps that change sound's speed by `speed`; one step goes no
/// further than half or double.
fn tempo(speed: f64) -> Vec<String> {
    let mut steps = Vec::new();
    let mut left = speed;
    while left > 2.0 + 1e-9 {
        steps.push("atempo=2".to_string());
        left /= 2.0;
    }
    while left < 0.5 - 1e-9 {
        steps.push("atempo=0.5".to_string());
        left /= 0.5;
    }
    if (left - 1.0).abs() > 1e-6 {
        steps.push(format!("atempo={}", num(left)));
    }
    steps
}

/// Turns and mirrors, in the order the interface applies them: the turn, then the mirror.
fn turn(clip: &EditClip) -> Vec<String> {
    let mut steps: Vec<String> = match clip.rotate {
        90 => vec!["transpose=clock".into()],
        180 => vec!["hflip".into(), "vflip".into()],
        270 => vec!["transpose=cclock".into()],
        _ => vec![],
    };
    if clip.flip_h {
        steps.push("hflip".into());
    }
    if clip.flip_v {
        steps.push("vflip".into());
    }
    steps
}

/// The blur of the background behind a clip in `Fit::Blur`, in pixels of
/// the frame: strong enough that nothing in it reads, as phone editors do.
/// A box blur's radius can be at most half the smaller side of the frame's
/// colour planes, which are half its size: this stays far inside that.
pub(crate) fn blur_radius((w, h): (u32, u32)) -> u32 {
    (w.min(h) / 12).max(2)
}

/// The steps that move a clip `length` seconds long from one view to the
/// other, in a frame `w`×`h`, easing in and out (smoothstep) as the
/// interface does. zoompan crops whole pixels of what it reads, which
/// makes a slow move shake; reading a picture twice the size halves that.
fn motion_steps(motion: &Motion, (w, h): (u32, u32), fps: u32, length: f64) -> Vec<String> {
    let p = format!("clip(it/{},0,1)", num(length.max(0.001)));
    let eased = format!("{p}*{p}*(3-2*{p})");
    let between = |a: f64, b: f64| {
        if (a - b).abs() < 1e-9 {
            num(a)
        } else {
            format!("({})+({})*{eased}", num(a), num(b - a))
        }
    };
    let (from, to) = (motion.from, motion.to);
    let (z, x, y) = (between(from.zoom, to.zoom), between(from.x, to.x), between(from.y, to.y));
    vec![
        format!("scale={}:{}", w * 2, h * 2),
        format!("zoompan=z='{z}':x='clip(({x})*iw-iw/zoom/2,0,iw-iw/zoom)':y='clip(({y})*ih-ih/zoom/2,0,ih-ih/zoom)':d=1:s={w}x{h}:fps={fps}"),
        "setsar=1".into(),
    ]
}

/// The lines of a text as they are drawn: each line's own top, from the middle of the block.
fn line_tops(lines: usize, middle: f64, font_size: f64) -> Vec<f64> {
    let height = font_size * LINE_HEIGHT;
    let top = middle - height * lines as f64 / 2.0;
    (0..lines).map(|i| top + height * i as f64 + (height - font_size) / 2.0).collect()
}

/// A line of text is this many times its letters' size apart from the next.
/// The interface draws with the same.
const LINE_HEIGHT: f64 = 1.25;

/// How long a text takes to fade in or out, in seconds.
fn fade_time(length: f64) -> f64 {
    (length / 3.0).min(0.4)
}

/// Where a font lives, by the name the interface gives it.
pub(crate) fn font_file(font: &str, bold: bool) -> Option<PathBuf> {
    let names: &[&str] = match (font, bold) {
        ("serif", false) => &["georgia.ttf", "Georgia.ttf", "DejaVuSerif.ttf"],
        ("serif", true) => &["georgiab.ttf", "Georgia Bold.ttf", "DejaVuSerif-Bold.ttf"],
        ("mono", false) => &["consola.ttf", "Menlo.ttc", "DejaVuSansMono.ttf"],
        ("mono", true) => &["consolab.ttf", "Menlo.ttc", "DejaVuSansMono-Bold.ttf"],
        ("display", _) => &["impact.ttf", "Impact.ttf", "DejaVuSans-Bold.ttf"],
        ("script", false) => &["segoesc.ttf", "Bradley Hand Bold.ttf", "DejaVuSerif-Italic.ttf"],
        ("script", true) => &["segoescb.ttf", "segoesc.ttf", "DejaVuSerif-BoldItalic.ttf"],
        (_, false) => &["arial.ttf", "Arial.ttf", "DejaVuSans.ttf"],
        (_, true) => &["arialbd.ttf", "Arial Bold.ttf", "DejaVuSans-Bold.ttf"],
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(windows) = std::env::var_os("WINDIR") {
        dirs.push(PathBuf::from(windows).join("Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft/Windows/Fonts"));
    }
    dirs.extend(
        ["/Library/Fonts", "/System/Library/Fonts/Supplemental", "/System/Library/Fonts", "/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/TTF", "/usr/share/fonts/dejavu"]
            .map(PathBuf::from),
    );
    let found = names.iter().flat_map(|name| dirs.iter().map(move |dir| dir.join(name))).find(|p| p.is_file());
    match found {
        Some(path) => Some(path),
        // Any font of the same weight rather than none.
        None if font != "sans" => font_file("sans", bold),
        None => None,
    }
}

/// Builds the render: the inputs, one filter graph, and how the file is written.
/// `fonts` finds a font's file by its name and weight.
pub(crate) fn plan(project: &EditProject, sources: &[Source], fonts: &dyn Fn(&str, bool) -> Option<PathBuf>) -> Plan {
    let fps = project.export.fps;
    let first = project.clips.first().zip(sources.first()).and_then(|(clip, source)| {
        let (w, h) = source.size?;
        Some(if clip.rotate % 180 == 90 { (h, w) } else { (w, h) })
    });
    let (w, h) = frame(&project.canvas.aspect, project.export.size, first);
    let length = project.length();
    let sound_only = project.export.format == ExportFormat::Mp3;
    let background = hex(&project.canvas.background);

    let mut args: Vec<String> = Vec::new();
    let mut graph: Vec<String> = Vec::new();
    let mut next_input = 0usize;
    let mut joined = String::new();
    // Every sound is made the same before sounds are joined or mixed.
    let shape = "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";
    for (i, (clip, source)) in project.clips.iter().zip(sources).enumerate() {
        // Each input this clip reads, by its place among all of FFmpeg's. For
        // the sound alone a site's picture stream is not read at all.
        let mut place: HashMap<usize, usize> = HashMap::new();
        for (k, input) in source.inputs.iter().enumerate() {
            if sound_only && source.audio != Some(k) {
                continue;
            }
            args.extend(input.before.iter().cloned());
            args.extend(["-i".to_string(), input.target.clone()]);
            place.insert(k, next_input);
            next_input += 1;
        }
        let out = num(clip.length());
        if !sound_only {
            let mut steps: Vec<String> = Vec::new();
            if clip.freeze {
                // The first picture alone; it is held for the clip's length below.
                steps.push("trim=end_frame=1".into());
            }
            steps.push(if clip.kind == ClipKind::Image {
                "setpts=PTS-STARTPTS".into()
            } else {
                format!("setpts=(PTS-STARTPTS)/{}", num(clip.speed()))
            });
            steps.extend(turn(clip));
            steps.extend(clip.look.ops().into_iter().map(op_filter));
            let start = match source.video.and_then(|k| place.get(&k)) {
                Some(k) => format!("[{k}:v:0]"),
                // No picture: the background colour for as long.
                None => format!("color=c={background}:s={w}x{h}:r={fps}:d={out},"),
            };
            // Backwards before the move, so a zoom in still zooms in as the clip plays.
            let mut ending = vec![format!("setsar=1,fps={fps},format=yuv420p")];
            if clip.reverse && !clip.freeze {
                ending.push("reverse".into());
            }
            if let Some(motion) = &clip.motion {
                ending.extend(motion_steps(motion, (w, h), fps, clip.length()));
            }
            ending.push(format!("tpad=stop_mode=clone:stop_duration={out},trim=duration={out},setpts=PTS-STARTPTS[v{i}]"));
            let tail = ending.join(",");
            match project.canvas.fit {
                Fit::Fit => {
                    steps.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2"));
                    steps.push(format!("pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color={background}"));
                    graph.push(format!("{start}{},{tail}", steps.join(",")));
                }
                Fit::Fill => {
                    steps.push(format!("scale={w}:{h}:force_original_aspect_ratio=increase"));
                    steps.push(format!("crop={w}:{h}"));
                    graph.push(format!("{start}{},{tail}", steps.join(",")));
                }
                Fit::Blur => {
                    let r = blur_radius((w, h));
                    graph.push(format!("{start}{},split[cb{i}][cf{i}]", steps.join(",")));
                    graph.push(format!("[cb{i}]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},boxblur={r}:2[bg{i}]"));
                    graph.push(format!("[cf{i}]scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2[fg{i}]"));
                    graph.push(format!("[bg{i}][fg{i}]overlay=(W-w)/2:(H-h)/2,{tail}"));
                }
            }
            joined.push_str(&format!("[v{i}]"));
        }
        match source.audio.filter(|_| !clip.muted && clip.volume > 0.0 && clip.kind != ClipKind::Image && !clip.freeze).and_then(|k| place.get(&k)) {
            Some(k) => {
                let mut steps = vec!["asetpts=PTS-STARTPTS".to_string()];
                steps.extend(tempo(clip.speed()));
                if clip.reverse {
                    steps.push("areverse".into());
                }
                if (clip.volume - 1.0).abs() > 1e-6 {
                    steps.push(format!("volume={}", num(clip.volume)));
                }
                steps.push(shape.into());
                steps.push(format!("apad,atrim=duration={out},asetpts=PTS-STARTPTS"));
                graph.push(format!("[{k}:a:0]{}[a{i}]", steps.join(",")));
            }
            // Silence for as long, so the clips after it keep their place.
            None => graph.push(format!("anullsrc=r=48000:cl=stereo,{shape},atrim=duration={out}[a{i}]")),
        }
        joined.push_str(&format!("[a{i}]"));
    }
    // The clips joined, into [vcat] and [acl].
    let n = project.clips.len();
    let overlaps = project.overlaps();
    if overlaps.iter().all(|d| *d <= 0.0) {
        if sound_only {
            graph.push(format!("{joined}concat=n={n}:v=0:a=1[acl]"));
        } else {
            graph.push(format!("{joined}concat=n={n}:v=1:a=1[vcat][acl]"));
        }
    } else {
        // Two at a time, each overlapping the one before by its transition:
        // the picture blends (xfade) and the sound crossfades over that while.
        let (mut v, mut a) = ("v0".to_string(), "a0".to_string());
        let mut running = project.clips[0].length();
        for i in 1..n {
            let d = overlaps[i - 1];
            let (vo, ao) = if i + 1 == n { ("vcat".to_string(), "acl".to_string()) } else { (format!("vj{i}"), format!("aj{i}")) };
            if d > 0.0 {
                let kind = project.clips[i - 1].transition.as_ref().map_or("fade", |t| t.kind.as_str());
                if !sound_only {
                    graph.push(format!("[{v}][v{i}]xfade=transition={}:duration={}:offset={}[{vo}]", xfade_name(kind), num(d), num(running - d)));
                }
                graph.push(format!("[{a}][a{i}]acrossfade=d={}[{ao}]", num(d)));
            } else {
                // A straight cut. Joined pictures keep the clips' time base,
                // which the next blend needs both its sides to share.
                if !sound_only {
                    graph.push(format!("[{v}][v{i}]concat=n=2:v=1:a=0,settb=1/{fps}[{vo}]"));
                }
                graph.push(format!("[{a}][a{i}]concat=n=2:v=0:a=1[{ao}]"));
            }
            running += project.clips[i].length() - d;
            v = vo;
            a = ao;
        }
    }

    // Music and voice-overs, each from its moment, mixed with the clips' sound.
    let mut mixed = vec!["[acl]".to_string()];
    for (j, sound) in project.sounds.iter().enumerate() {
        let start = sound.start_ms as f64 / 1000.0;
        let span = sound.span().min(length - start);
        if span <= 0.0 || sound.volume <= 0.0 {
            continue;
        }
        args.extend(["-ss".to_string(), seconds(sound.from_ms), "-t".to_string(), num(span), "-i".to_string(), sound.path.clone()]);
        let k = next_input;
        next_input += 1;
        let mut steps = vec!["asetpts=PTS-STARTPTS".to_string(), shape.to_string()];
        if (sound.volume - 1.0).abs() > 1e-6 {
            steps.push(format!("volume={}", num(sound.volume)));
        }
        let fade_in = (sound.fade_in_ms as f64 / 1000.0).min(span);
        let fade_out = (sound.fade_out_ms as f64 / 1000.0).min(span);
        if fade_in > 0.0 {
            steps.push(format!("afade=t=in:st=0:d={}", num(fade_in)));
        }
        if fade_out > 0.0 {
            steps.push(format!("afade=t=out:st={}:d={}", num(span - fade_out), num(fade_out)));
        }
        steps.push(format!("adelay=delays={}:all=1", sound.start_ms));
        graph.push(format!("[{k}:a:0]{}[s{j}]", steps.join(",")));
        mixed.push(format!("[s{j}]"));
    }
    // Videos over the video: their inputs, and their sound into the mix.
    // Their pictures are laid over below, by the input each was read as.
    let mut overlay_pictures: Vec<Option<usize>> = Vec::new();
    for (j, (overlay, source)) in project.overlays.iter().zip(sources.iter().skip(project.clips.len())).enumerate() {
        let start = overlay.start_ms as f64 / 1000.0;
        let span = overlay.span().min(length - start);
        let mut place: HashMap<usize, usize> = HashMap::new();
        if span > 0.0 {
            for (k, input) in source.inputs.iter().enumerate() {
                if sound_only && source.audio != Some(k) {
                    continue;
                }
                args.extend(input.before.iter().cloned());
                args.extend(["-i".to_string(), input.target.clone()]);
                place.insert(k, next_input);
                next_input += 1;
            }
        }
        overlay_pictures.push(source.video.and_then(|k| place.get(&k)).copied().filter(|_| !sound_only));
        if let Some(k) = source.audio.filter(|_| !overlay.muted && overlay.volume > 0.0).and_then(|k| place.get(&k)) {
            let mut steps = vec!["asetpts=PTS-STARTPTS".to_string(), shape.to_string()];
            if (overlay.volume - 1.0).abs() > 1e-6 {
                steps.push(format!("volume={}", num(overlay.volume)));
            }
            steps.push(format!("apad,atrim=duration={}", num(span)));
            steps.push(format!("adelay=delays={}:all=1", overlay.start_ms));
            graph.push(format!("[{k}:a:0]{}[p{j}]", steps.join(",")));
            mixed.push(format!("[p{j}]"));
        }
    }
    let mut sound = "[acl]".to_string();
    if mixed.len() > 1 {
        // Added as they are, not each turned down to make room for the others.
        graph.push(format!("{}amix=inputs={}:duration=first:dropout_transition=0:normalize=0[amix]", mixed.concat(), mixed.len()));
        sound = "[amix]".into();
    }
    // The whole video's fades, at most half its length each.
    let fade_in = (project.fade_in_ms as f64 / 1000.0).min(length / 2.0);
    let fade_out = (project.fade_out_ms as f64 / 1000.0).min(length / 2.0);
    let mut ends: Vec<(&str, String)> = Vec::new();
    if fade_in > 0.0 {
        ends.push(("in", format!("st=0:d={}", num(fade_in))));
    }
    if fade_out > 0.0 {
        ends.push(("out", format!("st={}:d={}", num(length - fade_out), num(fade_out))));
    }
    let sound_ends: Vec<String> = ends.iter().map(|(way, when)| format!("afade=t={way}:{when}")).collect();
    graph.push(format!("{sound}{}[aout]", if sound_ends.is_empty() { "anull".to_string() } else { sound_ends.join(",") }));

    let mut texts = Vec::new();
    let mut font_files: Vec<(String, PathBuf)> = Vec::new();
    if !sound_only {
        let mut last = "vcat".to_string();
        // Videos over the video first, then pictures, so words stay readable over both.
        for (j, (overlay, picture)) in project.overlays.iter().zip(&overlay_pictures).enumerate() {
            let Some(k) = picture else { continue };
            let width = (((overlay.width * w as f64) / 2.0).round() as u32).max(1) * 2;
            let mut steps = vec![format!("setpts=PTS-STARTPTS,fps={fps},scale={width}:-2,setsar=1")];
            if overlay.border {
                let b = ((BORDER * w.min(h) as f64).round() as u32).max(1);
                steps.push(format!("pad=iw+{}:ih+{}:{b}:{b}:color=white", b * 2, b * 2));
            }
            // Its first picture at its moment; before that the video shows as it is.
            steps.push(format!("setpts=PTS+{}/TB", seconds(overlay.start_ms)));
            graph.push(format!("[{k}:v:0]{}[pv{j}]", steps.join(",")));
            let (s, e) = (seconds(overlay.start_ms), seconds(overlay.end_ms));
            graph.push(format!(
                "[{last}][pv{j}]overlay=x={}-w/2:y={}-h/2:enable='between(t,{s},{e})':eof_action=pass[po{j}]",
                num(overlay.x * w as f64),
                num(overlay.y * h as f64)
            ));
            last = format!("po{j}");
        }
        // Pictures next.
        for (j, image) in project.images.iter().enumerate() {
            args.extend(still(fps, length));
            args.extend(["-i".to_string(), image.path.clone()]);
            let k = next_input;
            next_input += 1;
            let width = ((image.width * w as f64).round() as u32).max(2);
            let (s, e) = (seconds(image.start_ms), seconds(image.end_ms));
            graph.push(format!("[{k}:v:0]scale={width}:-1,format=rgba,colorchannelmixer=aa={}[im{j}]", num(image.opacity)));
            graph.push(format!(
                "[{last}][im{j}]overlay=x={}-w/2:y={}-h/2:enable='between(t,{s},{e})':eof_action=pass[ov{j}]",
                num(image.x * w as f64),
                num(image.y * h as f64)
            ));
            last = format!("ov{j}");
        }
        let mut draws: Vec<String> = Vec::new();
        for (t, layer) in project.texts.iter().enumerate() {
            let font_size = layer.size * h as f64;
            let lines: Vec<&str> = layer.text.trim_end().split('\n').map(|l| l.trim_end_matches('\r')).collect();
            let font = fonts(&layer.font, layer.bold).map(|path| {
                let name = format!("font-{}{}.{}", layer.font, if layer.bold { "-bold" } else { "" }, path.extension().and_then(|e| e.to_str()).unwrap_or("ttf"));
                if !font_files.iter().any(|(n, _)| *n == name) {
                    font_files.push((name.clone(), path));
                }
                name
            });
            let (s, e) = (layer.start_ms as f64 / 1000.0, layer.end_ms.min((length * 1000.0) as u64 + 1000) as f64 / 1000.0);
            for (li, (line, top)) in lines.iter().zip(line_tops(lines.len(), layer.y * h as f64, font_size)).enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let file = format!("text-{t}-{li}.txt");
                texts.push((file.clone(), line.to_string()));
                let mut options = Vec::new();
                if let Some(font) = &font {
                    options.push(format!("fontfile={font}"));
                }
                options.push(format!("textfile={file}"));
                options.push("expansion=none".into());
                options.push(format!("fontsize={}", num(font_size)));
                options.push(format!("fontcolor={}", hex(&layer.color)));
                options.push(format!("x={}-text_w/2", num(layer.x * w as f64)));
                options.push(format!("y={}", num(top)));
                match &layer.background {
                    Some(band) => {
                        options.push("box=1".into());
                        options.push(format!("boxcolor={}", hex(band)));
                        options.push(format!("boxborderw={}", (font_size * 0.22).round().max(1.0)));
                    }
                    None => {
                        let offset = (font_size / 24.0).round().max(1.0);
                        options.push(format!("shadowcolor=0x000000@0.5:shadowx={offset}:shadowy={offset}"));
                    }
                }
                options.push(format!("enable='between(t,{},{})'", num(s), num(e)));
                if layer.fade {
                    let f = num(fade_time(e - s));
                    let (s, e) = (num(s), num(e));
                    options.push(format!("alpha='if(lt(t,{s}+{f}),(t-{s})/{f},if(gt(t,{e}-{f}),({e}-t)/{f},1))'"));
                }
                draws.push(format!("drawtext={}", options.join(":")));
            }
        }
        draws.extend(ends.iter().map(|(way, when)| format!("fade=t={way}:{when}")));
        let finish = if draws.is_empty() { "null".to_string() } else { draws.join(",") };
        graph.push(format!("[{last}]{finish}[vout]"));
    }

    args.extend(["-filter_complex".to_string(), graph.join(";")]);
    if sound_only {
        args.extend(["-map", "[aout]", "-c:a", "libmp3lame", "-q:a", "2"].map(String::from));
    } else {
        args.extend(
            ["-map", "[vout]", "-map", "[aout]", "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]
                .map(String::from),
        );
        args.extend(["-r".to_string(), fps.to_string()]);
    }
    args.extend(["-t".to_string(), num(length)]);
    args.extend(["-f".to_string(), if sound_only { "mp3" } else { "mp4" }.to_string()]);
    Plan { args, texts, fonts: font_files, size: (w, h), length }
}

// ---------- files on this computer ----------

/// A file the user adds to a project, as the editor shows it.
#[derive(Clone, Debug, Serialize)]
pub struct EditMedia {
    pub kind: ClipKind,
    pub path: String,
    /// The file's name, to show.
    pub name: String,
    /// A picture has none.
    pub duration_ms: Option<u64>,
    /// As it plays, turned the way the file says.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub has_audio: bool,
    /// The stream the player reads it from (see `PreviewChunk`); `None`
    /// for a kind of file a player here cannot show.
    pub stream: Option<String>,
}

/// What FFmpeg reads of a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Probed {
    pub duration_ms: Option<u64>,
    pub size: Option<(u32, u32)>,
    pub has_video: bool,
    pub has_audio: bool,
}

const PICTURES: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

fn is_picture(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| PICTURES.contains(&e.to_ascii_lowercase().as_str()))
}

/// Reads what `ffmpeg -i` says of a file.
pub(crate) fn read_probe(report: &str) -> Probed {
    let mut probed = Probed::default();
    let mut turned = false;
    for line in report.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Duration:") {
            let stamp = rest.split(',').next().unwrap_or("").trim();
            let parts: Vec<f64> = stamp.split(':').filter_map(|p| p.parse().ok()).collect();
            if parts.len() == 3 {
                probed.duration_ms = Some(((parts[0] * 3600.0 + parts[1] * 60.0 + parts[2]) * 1000.0).round() as u64);
            }
        } else if line.starts_with("Stream #") && line.contains("Video:") && !line.contains("(attached pic)") {
            if !probed.has_video {
                probed.has_video = true;
                // "1920x1080" after the coding's name; a codec tag's "0x31637661" has a one-digit front.
                probed.size = line
                    .split(|c: char| c == ',' || c == ' ')
                    .filter_map(|part| {
                        let (w, h) = part.split_once('x')?;
                        if w.len() < 2 || h.len() < 2 {
                            return None;
                        }
                        Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
                    })
                    .next();
            }
        } else if line.starts_with("Stream #") && line.contains("Audio:") {
            probed.has_audio = true;
        } else if line.contains("rotation of") && probed.has_video && !turned {
            // A phone's upright video is stored on its side; players turn it back.
            let degrees: f64 = line.split("rotation of").nth(1).and_then(|r| r.trim().split(' ').next()?.parse().ok()).unwrap_or(0.0);
            if (degrees.abs().round() as i64) % 180 == 90 {
                probed.size = probed.size.map(|(w, h)| (h, w));
            }
            turned = true;
        }
    }
    probed
}

async fn probe(ffmpeg: &Path, path: &Path) -> Result<Probed, String> {
    let out = command(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("could not start FFmpeg: {e}"))?;
    let report = String::from_utf8_lossy(&out.stderr);
    if report.contains("No such file or directory") {
        return Err(format!("{} could not be found", path.display()));
    }
    let probed = read_probe(&report);
    if !probed.has_video && !probed.has_audio {
        return Err("This file is not a video or a picture FFmpeg can read".into());
    }
    Ok(probed)
}

fn ffmpeg() -> Result<PathBuf, String> {
    find_tool("ffmpeg").ok_or_else(|| "FFmpeg is not installed. Install it from Settings › Tools to edit videos.".to_string())
}

/// Looks at a file the user adds to a project.
pub(crate) async fn media(path: &str) -> Result<EditMedia, String> {
    let file = PathBuf::from(path.trim());
    if !file.is_file() {
        return Err(format!("{} could not be found", file.display()));
    }
    let probed = probe(&ffmpeg()?, &file).await?;
    let picture = is_picture(&file);
    Ok(EditMedia {
        kind: if picture {
            ClipKind::Image
        } else if probed.has_video {
            ClipKind::File
        } else {
            ClipKind::Sound
        },
        path: file.to_string_lossy().into_owned(),
        name: file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        duration_ms: if picture { None } else { probed.duration_ms },
        width: probed.size.map(|s| s.0),
        height: probed.size.map(|s| s.1),
        has_audio: probed.has_audio && !picture,
        stream: crate::clip::offer_file(&file),
    })
}

// ---------- rendering ----------

/// The render under way, with its way to stop. One at a time.
fn rendering() -> &'static Mutex<Option<CancellationToken>> {
    static NOW: OnceLock<Mutex<Option<CancellationToken>>> = OnceLock::new();
    NOW.get_or_init(Default::default)
}

/// Stops the render under way, if there is one.
pub(crate) fn cancel() {
    if let Some(token) = rendering().lock().unwrap().as_ref() {
        token.cancel();
    }
}

/// Clears the render under way when it ends, however it ends.
struct Ending;

impl Drop for Ending {
    fn drop(&mut self) {
        *rendering().lock().unwrap() = None;
    }
}

/// Removes the render's working folder when it ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A name in `dir` no file has yet: "Name.mp4", else "Name (2).mp4"...
fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    (1..)
        .map(|n| if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") })
        .map(|name| dir.join(name))
        .find(|p| !p.exists() && !p.with_extension(format!("{ext}.part")).exists())
        .expect("a free name")
}

/// Reads every clip's source: files are looked at, video pages read through yt-dlp.
async fn resolve(inner: &Arc<Inner>, project: &EditProject, ffmpeg: &Path) -> Result<Vec<Source>, String> {
    let mut probed: HashMap<String, Probed> = HashMap::new();
    let mut answers: HashMap<String, Arc<Value>> = HashMap::new();
    let mut sources = Vec::new();
    for (i, clip) in project.clips.iter().enumerate() {
        let source = match clip.kind {
            // A sound file is refused as a clip before this (`problem`).
            ClipKind::File | ClipKind::Image | ClipKind::Sound => {
                if !probed.contains_key(&clip.source) {
                    let found = probe(ffmpeg, Path::new(&clip.source)).await.map_err(|e| format!("Clip {}: {e}", i + 1))?;
                    probed.insert(clip.source.clone(), found);
                }
                file_source(clip, &probed[&clip.source], project.export.fps)
            }
            ClipKind::Link => {
                if !answers.contains_key(&clip.source) {
                    let answer = match crate::media::kept_answer(&clip.source) {
                        Some(kept) => kept,
                        None => crate::media::ytdlp_answer(inner, &clip.source).await.map_err(|e| format!("Clip {}: {e}", i + 1))?,
                    };
                    answers.insert(clip.source.clone(), answer);
                }
                link_source(&answers[&clip.source], clip, project.export.size).map_err(|e| format!("Clip {}: {e}", i + 1))?
            }
        };
        sources.push(source);
    }
    for (i, overlay) in project.overlays.iter().enumerate() {
        let clip = overlay.as_clip();
        let fail = |e: String| format!("Picture-in-picture {}: {e}", i + 1);
        let source = match clip.kind {
            ClipKind::Link => {
                if !answers.contains_key(&clip.source) {
                    let answer = match crate::media::kept_answer(&clip.source) {
                        Some(kept) => kept,
                        None => crate::media::ytdlp_answer(inner, &clip.source).await.map_err(fail)?,
                    };
                    answers.insert(clip.source.clone(), answer);
                }
                link_source(&answers[&clip.source], &clip, project.export.size).map_err(fail)?
            }
            _ => {
                if !probed.contains_key(&clip.source) {
                    let found = probe(ffmpeg, Path::new(&clip.source)).await.map_err(fail)?;
                    probed.insert(clip.source.clone(), found);
                }
                file_source(&clip, &probed[&clip.source], project.export.fps)
            }
        };
        sources.push(source);
    }
    for image in &project.images {
        if !Path::new(&image.path).is_file() {
            return Err(format!("{} could not be found", image.path));
        }
    }
    for (i, sound) in project.sounds.iter().enumerate() {
        let found = match probed.get(&sound.path) {
            Some(found) => found.clone(),
            None => probe(ffmpeg, Path::new(&sound.path)).await.map_err(|e| format!("Sound {}: {e}", i + 1))?,
        };
        if !found.has_audio {
            return Err(format!("Sound {}: this file has no sound", i + 1));
        }
    }
    Ok(sources)
}

/// Keeps a voice-over recorded in the editor in `dir`, as a file every
/// player can seek in. What the window records (WebM or MP4, as its engine
/// makes it) often says nothing of its length, so it is written again with
/// FFmpeg, as AAC in an .m4a.
pub(crate) async fn keep_voice(recorded: &[u8], dir: &Path) -> Result<EditMedia, String> {
    if recorded.is_empty() {
        return Err("Nothing was recorded".into());
    }
    let ffmpeg = ffmpeg()?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make the voice-over folder: {e}"))?;
    let out = free_path(dir, "Voice-over", "m4a");
    // FFmpeg tells the kind of recording from what is in it, not its name.
    let raw = out.with_extension("m4a.part");
    std::fs::write(&raw, recorded).map_err(|e| format!("could not keep the recording: {e}"))?;
    let made = command(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&raw)
        .args(["-vn", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart", "-f", "mp4"])
        .arg(&out)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await;
    let _ = std::fs::remove_file(&raw);
    let made = made.map_err(|e| format!("could not start FFmpeg: {e}"))?;
    if !made.status.success() {
        let _ = std::fs::remove_file(&out);
        let why = String::from_utf8_lossy(&made.stderr).lines().last().unwrap_or("an unknown error").to_string();
        return Err(format!("The recording could not be kept: {why}"));
    }
    media(&out.to_string_lossy()).await
}

// ---------- captions ----------

/// A line of a video's subtitles, timed in the video it belongs to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Caption {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// "00:01:02.500", "01:02.500" or "00:01:02,500" (as .srt writes it), in seconds.
fn stamp_seconds(text: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut parts = 0;
    for part in text.trim().split(':') {
        total = total * 60.0 + part.replace(',', ".").parse::<f64>().ok().filter(|v| *v >= 0.0)?;
        parts += 1;
    }
    (2..=3).contains(&parts).then_some(total)
}

/// A caption's line as plain words, without the marks that time each word
/// or set its look ("<00:00:01.200><c> word</c>", "<i>", "{\an8}").
fn caption_words(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut skipping: Option<char> = None;
    for c in line.chars() {
        match skipping {
            Some(close) if c == close => skipping = None,
            Some(_) => {}
            None if c == '<' => skipping = Some('>'),
            None if c == '{' => skipping = Some('}'),
            None => out.push(c),
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of a .vtt or .srt file as they are shown, in order. The
/// transcript (transcript.rs) reads the same files into paragraphs; this
/// keeps each line's time instead.
///
/// `rolling`: captions a site made, which show the line before again above
/// the new one. Each line is kept once, from when it first shows until the
/// next one does.
pub(crate) fn read_captions(file: &str, rolling: bool) -> Vec<Caption> {
    let mut cues: Vec<(f64, f64, Vec<String>)> = Vec::new();
    let mut open = false;
    for line in file.trim_start_matches('\u{feff}').lines() {
        let times = line.split_once("-->").and_then(|(from, to)| Some((stamp_seconds(from)?, stamp_seconds(to.split_whitespace().next()?)?)));
        if let Some((start, end)) = times {
            cues.push((start, end, Vec::new()));
            open = true;
        } else if line.is_empty() {
            // An empty line ends a cue. A line of spaces does not: YouTube
            // starts its cues with one.
            open = false;
        } else if open {
            let words = caption_words(line);
            if !words.is_empty() {
                cues.last_mut().expect("a cue is open").2.push(words);
            }
        }
    }
    let ms = |s: f64| (s * 1000.0).round() as u64;
    let mut found: Vec<Caption> = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    for (start, end, lines) in cues {
        let fresh: Vec<&String> = lines.iter().filter(|l| !(rolling && shown.contains(l))).collect();
        if !fresh.is_empty() {
            let text = fresh.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("\n");
            found.push(Caption { start_ms: ms(start), end_ms: ms(end), text });
        }
        if !lines.is_empty() {
            shown = lines;
        }
    }
    if rolling {
        for i in 1..found.len() {
            let next = found[i].start_ms;
            if next > found[i - 1].start_ms {
                found[i - 1].end_ms = next;
            }
        }
    }
    found.retain(|c| c.end_ms > c.start_ms);
    found
}

/// A video page's subtitles, timed: written by a person where the video has
/// them, else the captions the site made from its sound.
pub(crate) async fn captions(inner: &Arc<Inner>, url: &str) -> Result<Vec<Caption>, String> {
    let answer = match crate::media::kept_answer(url) {
        Some(kept) => kept,
        None => crate::media::ytdlp_answer(inner, url).await?,
    };
    let track = crate::transcript::pick(&answer).ok_or("This video has no subtitles, and the site made no captions for it")?;
    let tracks = answer
        .get(if track.auto { "automatic_captions" } else { "subtitles" })
        .and_then(|all| all.get(&track.lang))
        .and_then(|t| t.as_array())
        .ok_or("This video's captions could not be found")?;
    let of_kind = |ext: &str| tracks.iter().find(|f| text(f, "ext") == Some(ext) && text(f, "url").is_some_and(|u| u.starts_with("http")));
    let chosen = of_kind("vtt").or_else(|| of_kind("srt")).ok_or("This video's captions come in a form the editor cannot read")?;
    let link = text(chosen, "url").unwrap_or_default();
    let reply = inner.client()?.get(link).send().await.map_err(|e| format!("The captions could not be fetched: {e}"))?;
    if !reply.status().is_success() {
        return Err(format!("The captions could not be fetched: the site answered {}", reply.status()));
    }
    let file = reply.text().await.map_err(|e| format!("The captions could not be fetched: {e}"))?;
    let found = read_captions(&file, track.auto || file.contains("<c>"));
    if found.is_empty() {
        return Err("This video's captions are empty".into());
    }
    Ok(found)
}

// ---------- saved projects ----------

/// A project saved under a name, as the editor lists them.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SavedEdit {
    pub name: String,
    /// When it was last saved, in thousandths of a second since 1970.
    pub saved_ms: u64,
}

const PROJECT_EXT: &str = "rushedit";
/// The form a saved project is written in. A project saved in a later form
/// is not opened, rather than opened wrong.
const PROJECT_VERSION: u64 = 1;

fn project_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
    // sanitize gives a name of its own to an empty one; a project needs the user's.
    let stem = crate::probe::sanitize(name.trim());
    if name.trim().is_empty() || stem.is_empty() {
        return Err("Give the project a name".into());
    }
    Ok(dir.join(format!("{stem}.{PROJECT_EXT}")))
}

/// Saves the editor's project under `name` in `dir`, over one saved under
/// the same name before. The engine keeps `doc` as the interface gives it:
/// the interface's own description of the edit, which it reads back.
pub(crate) fn save_project(dir: &Path, name: &str, doc: &Value) -> Result<SavedEdit, String> {
    let file = project_file(dir, name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make the projects folder: {e}"))?;
    let saved_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let whole = serde_json::json!({ "version": PROJECT_VERSION, "name": name.trim(), "saved_ms": saved_ms, "doc": doc });
    // Written beside it, then put in its place, so a project is never left half written.
    let part = file.with_extension(format!("{PROJECT_EXT}.part"));
    std::fs::write(&part, serde_json::to_vec(&whole).map_err(|e| e.to_string())?).map_err(|e| format!("could not save the project: {e}"))?;
    std::fs::rename(&part, &file).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("could not save the project: {e}")
    })?;
    Ok(SavedEdit { name: name.trim().to_string(), saved_ms })
}

fn read_saved(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// The projects saved in `dir`, the last saved first.
pub(crate) fn saved_projects(dir: &Path) -> Vec<SavedEdit> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<SavedEdit> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(PROJECT_EXT))
        .filter_map(|p| {
            let saved = read_saved(&p)?;
            Some(SavedEdit { name: saved.get("name")?.as_str()?.to_string(), saved_ms: saved.get("saved_ms").and_then(|v| v.as_u64()).unwrap_or(0) })
        })
        .collect();
    found.sort_by(|a, b| b.saved_ms.cmp(&a.saved_ms).then_with(|| a.name.cmp(&b.name)));
    found
}

/// The project saved under `name`, as the interface gave it.
pub(crate) fn open_project(dir: &Path, name: &str) -> Result<Value, String> {
    let file = project_file(dir, name)?;
    let saved = read_saved(&file).ok_or_else(|| format!("The project \"{}\" could not be read", name.trim()))?;
    if saved.get("version").and_then(|v| v.as_u64()).unwrap_or(0) > PROJECT_VERSION {
        return Err("This project was saved by a newer version of the app".into());
    }
    saved.get("doc").cloned().ok_or_else(|| format!("The project \"{}\" could not be read", name.trim()))
}

pub(crate) fn delete_project(dir: &Path, name: &str) -> Result<(), String> {
    std::fs::remove_file(project_file(dir, name)?).map_err(|e| format!("could not delete the project: {e}"))
}

/// Renders a project into the downloads folder; tells how far along it is,
/// from 0 to 1, as it goes. Resolves with the finished file.
pub(crate) async fn render(inner: &Arc<Inner>, project: EditProject, progress: Arc<dyn Fn(f64) + Send + Sync>) -> Result<PathBuf, String> {
    if let Some(problem) = project.problem() {
        return Err(problem);
    }
    let ffmpeg = ffmpeg()?;
    let cancel = CancellationToken::new();
    {
        let mut now = rendering().lock().unwrap();
        if now.is_some() {
            return Err("Another video is being exported. Wait for it to finish, or stop it.".into());
        }
        *now = Some(cancel.clone());
    }
    let _ending = Ending;
    progress(0.0);
    let sources = tokio::select! {
        _ = cancel.cancelled() => return Err("Export stopped".into()),
        found = resolve(inner, &project, &ffmpeg) => found?,
    };
    let plan = plan(&project, &sources, &font_file);

    // Text and fonts are read from a folder of their own under short
    // names, which keeps paths (a drive's colon, a quote in a name) out of
    // the filter graph, where each would need escaping.
    let work = std::env::temp_dir().join(format!("rushdownload-edit-{}-{}", std::process::id(), crate::clip::token()));
    std::fs::create_dir_all(&work).map_err(|e| format!("could not make a working folder: {e}"))?;
    let _scratch = Scratch(work.clone());
    for (name, contents) in &plan.texts {
        std::fs::write(work.join(name), contents).map_err(|e| format!("could not write the text: {e}"))?;
    }
    for (name, from) in &plan.fonts {
        std::fs::copy(from, work.join(name)).map_err(|e| format!("could not use the font {}: {e}", from.display()))?;
    }

    let dir = inner.download_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not make the downloads folder: {e}"))?;
    let stem = crate::probe::sanitize(project.name.trim());
    let stem = if stem.is_empty() { "Edited video".to_string() } else { stem };
    let ext = if project.export.format == ExportFormat::Mp3 { "mp3" } else { "mp4" };
    let out = free_path(&dir, &stem, ext);
    let part = out.with_extension(format!("{ext}.part"));

    let mut cmd = command(&ffmpeg);
    cmd.current_dir(&work)
        .args(["-hide_banner", "-nostats", "-loglevel", "error", "-y", "-progress", "pipe:1"])
        .args(&plan.args)
        .arg(&part)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("could not start FFmpeg: {e}"))?;
    let stderr = child.stderr.take().expect("piped");
    let said = tokio::spawn(async move {
        let mut lines = OutputLines::new(stderr);
        let mut kept: Vec<String> = Vec::new();
        while let Some(line) = lines.next_line().await {
            if !line.trim().is_empty() {
                kept.push(line);
                if kept.len() > 20 {
                    kept.remove(0);
                }
            }
        }
        kept
    });
    let mut lines = OutputLines::new(child.stdout.take().expect("piped"));
    let length = plan.length.max(0.001);
    let finished = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                crate::media::kill_tree(&mut child).await;
                let _ = std::fs::remove_file(&part);
                return Err("Export stopped".into());
            }
            line = lines.next_line() => match line {
                Some(line) => {
                    if let Some(at) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                        progress((at / 1e6 / length).clamp(0.0, 0.999));
                    }
                }
                None => break child.wait().await.map_err(|e| format!("FFmpeg failed: {e}"))?,
            }
        }
    };
    let said = said.await.unwrap_or_default();
    if !finished.success() {
        let _ = std::fs::remove_file(&part);
        let why = said.last().cloned().unwrap_or_else(|| "an unknown error".into());
        tracing::debug!("an edit could not be rendered: {}", said.join(" | "));
        return Err(format!("The video could not be exported: {why}"));
    }
    std::fs::rename(&part, &out).map_err(|e| format!("could not name the finished file: {e}"))?;
    progress(1.0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn clip(kind: ClipKind, source: &str, start_ms: u64, end_ms: u64) -> EditClip {
        EditClip {
            kind,
            source: source.into(),
            start_ms,
            end_ms,
            speed: 1.0,
            volume: 1.0,
            muted: false,
            rotate: 0,
            flip_h: false,
            flip_v: false,
            look: Look::default(),
            transition: None,
            motion: None,
            reverse: false,
            freeze: false,
        }
    }

    fn file(size: (u32, u32), audio: bool) -> Source {
        Source { inputs: vec![Input { before: vec![], target: "in.mp4".into() }], video: Some(0), audio: audio.then_some(0), size: Some(size) }
    }

    #[test]
    fn a_project_is_read_as_the_interface_sends_it() {
        let read: EditProject = serde_json::from_value(json!({
            "name": "Trip",
            "clips": [{ "kind": "file", "source": "D:\\a.mp4", "start_ms": 0, "end_ms": 4000 }],
        }))
        .unwrap();
        assert_eq!(read.clips[0].speed, 1.0);
        assert_eq!(read.clips[0].look, Look::default());
        assert_eq!(read.canvas, Canvas::default());
        assert_eq!(read.export, ExportSettings::default());
        assert!(read.problem().is_none());
        assert_eq!(read.length(), 4.0);

        let mut fast = read.clone();
        fast.clips[0].speed = 2.0;
        assert_eq!(fast.length(), 2.0);
        fast.clips[0].speed = 8.0;
        assert!(fast.problem().is_some());
        let mut none = read.clone();
        none.clips.clear();
        assert!(none.problem().is_some());
        let mut late = read.clone();
        late.texts.push(TextLayer {
            text: "hi".into(),
            start_ms: 9000,
            end_ms: 10_000,
            x: 0.5,
            y: 0.5,
            size: 0.07,
            color: "#ffffff".into(),
            background: None,
            font: "sans".into(),
            bold: false,
            fade: false,
        });
        assert!(late.problem().unwrap().contains("not on screen"));
    }

    #[test]
    fn the_looks_are_the_css_functions() {
        // At their neutral amounts the mixing steps change nothing.
        let same = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        for op in [Op::Saturate(1.0), Op::Grayscale(0.0), Op::Sepia(0.0), Op::Warmth(0.0)] {
            let m = matrix(op).unwrap();
            for (a, b) in m.iter().zip(same) {
                assert!((a - b).abs() < 1e-3, "{op:?}: {m:?}");
            }
        }
        // Grey keeps white white: each row adds up to one.
        let grey = matrix(Op::Grayscale(1.0)).unwrap();
        for row in grey.chunks(3) {
            assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-3);
        }
        assert_eq!(op_filter(Op::Brightness(1.2)), "lutrgb=r='clip(val*1.2,0,255)':g='clip(val*1.2,0,255)':b='clip(val*1.2,0,255)'");
        assert!(op_filter(Op::Saturate(0.0)).starts_with("colorchannelmixer=rr=0.213:rg=0.715:rb=0.072:"));
        let look = Look { filter: "mono".into(), brightness: 1.0, contrast: 1.2, saturation: 1.0, warmth: 0.1 };
        assert_eq!(look.ops(), vec![Op::Grayscale(1.0), Op::Contrast(1.1), Op::Contrast(1.2), Op::Warmth(0.1)]);
        assert!(Look::default().ops().is_empty());
        for name in FILTERS {
            assert!(!preset(name).is_empty(), "{name}");
        }
    }

    #[test]
    fn the_frame_has_the_shape_asked_for() {
        assert_eq!(frame("9:16", 1080, None), (1080, 1920));
        assert_eq!(frame("16:9", 720, None), (1280, 720));
        assert_eq!(frame("1:1", 480, None), (480, 480));
        assert_eq!(frame("4:5", 1080, None), (1080, 1350));
        // Odd sizes are made even, as H.264 needs.
        assert_eq!(frame("9:16", 480, None), (480, 854));
        assert_eq!(frame("source", 720, Some((1080, 1920))), (720, 1280));
        assert_eq!(frame("source", 720, Some((640, 480))), (960, 720));
        assert_eq!(frame("source", 720, None), (1280, 720));
    }

    #[test]
    fn sound_is_sped_up_in_steps_of_at_most_double() {
        assert_eq!(tempo(1.0), Vec::<String>::new());
        assert_eq!(tempo(1.5), vec!["atempo=1.5"]);
        assert_eq!(tempo(4.0), vec!["atempo=2", "atempo=2"]);
        assert_eq!(tempo(0.25), vec!["atempo=0.5", "atempo=0.5"]);
        assert_eq!(tempo(3.0), vec!["atempo=2", "atempo=1.5"]);
    }

    #[test]
    fn a_project_becomes_one_filter_graph() {
        let mut a = clip(ClipKind::File, "a.mp4", 1500, 5500);
        a.speed = 2.0;
        a.rotate = 90;
        a.look.filter = "vivid".into();
        let mut b = clip(ClipKind::File, "b.mp4", 0, 3000);
        b.muted = true;
        b.flip_h = true;
        let picture = clip(ClipKind::Image, "c.png", 0, 2000);
        let project = EditProject {
            name: "Trip".into(),
            clips: vec![a, b, picture],
            texts: vec![TextLayer {
                text: "Hello\nthere".into(),
                start_ms: 500,
                end_ms: 3000,
                x: 0.5,
                y: 0.8,
                size: 0.05,
                color: "#ffcc00".into(),
                background: Some("#000000".into()),
                font: "sans".into(),
                bold: true,
                fade: true,
            }],
            images: vec![ImageLayer { path: "D:\\logo.png".into(), start_ms: 0, end_ms: 6000, x: 0.85, y: 0.1, width: 0.2, opacity: 0.8 }],
            canvas: Canvas { aspect: "9:16".into(), fit: Fit::Blur, background: "#101010".into() },
            export: ExportSettings { size: 720, fps: 30, format: ExportFormat::Mp4 },
            ..Default::default()
        };
        assert!(project.problem().is_none(), "{:?}", project.problem());
        let sources = [
            file((1920, 1080), true),
            file((1280, 720), true),
            Source { inputs: vec![Input { before: still(30, 2.0), target: "c.png".into() }], video: Some(0), audio: None, size: Some((800, 600)) },
        ];
        let plan = plan(&project, &sources, &|_, _| Some(PathBuf::from("C:\\Windows\\Fonts\\arialbd.ttf")));
        assert_eq!(plan.size, (720, 1280));
        assert_eq!(plan.length, 2.0 + 3.0 + 2.0);
        let graph = &plan.args[plan.args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        println!("{graph}");
        // The first clip: twice as fast, turned, coloured, over its own blur.
        assert!(graph.contains("[0:v:0]setpts=(PTS-STARTPTS)/2,transpose=clock,lutrgb="));
        assert!(graph.contains("split[cb0][cf0]"));
        assert!(graph.contains("boxblur=60:2"));
        assert!(graph.contains("[0:a:0]asetpts=PTS-STARTPTS,atempo=2,"));
        // The second is silent and mirrored; the picture has no sound of its own.
        assert!(graph.contains("hflip"));
        assert!(graph.contains("anullsrc=r=48000:cl=stereo,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,atrim=duration=3[a1]"));
        assert!(graph.contains("atrim=duration=2[a2]"));
        assert!(graph.contains("[v0][a0][v1][a1][v2][a2]concat=n=3:v=1:a=1[vcat][acl]"));
        assert!(graph.contains("[acl]anull[aout]"));
        // The sticker, then each line of the text on its own.
        assert!(graph.contains("[3:v:0]scale=144:-1,format=rgba,colorchannelmixer=aa=0.8[im0]"));
        assert!(graph.contains("[vcat][im0]overlay=x=612-w/2:y=128-h/2:enable='between(t,0,6)'"));
        assert!(graph.contains("drawtext=fontfile=font-sans-bold.ttf:textfile=text-0-0.txt:expansion=none:fontsize=64:fontcolor=0xffcc00:x=360-text_w/2"));
        assert!(graph.contains("textfile=text-0-1.txt"));
        assert!(graph.contains("box=1:boxcolor=0x000000"));
        assert!(graph.contains("alpha='if(lt(t,0.5+0.4),(t-0.5)/0.4,"));
        assert!(graph.ends_with("[vout]"));
        assert_eq!(plan.texts, vec![("text-0-0.txt".to_string(), "Hello".to_string()), ("text-0-1.txt".to_string(), "there".to_string())]);
        assert_eq!(plan.fonts.len(), 1);
        // Inputs in order: the three clips, then the sticker, read as a still for the whole video.
        let inputs: Vec<&String> = plan.args.iter().enumerate().filter(|(i, _)| *i > 0 && plan.args[i - 1] == "-i").map(|(_, a)| a).collect();
        assert_eq!(inputs, ["in.mp4", "in.mp4", "c.png", "D:\\logo.png"]);
        assert!(plan.args.windows(2).any(|w| w == ["-t", "7"]));
        assert!(plan.args.ends_with(&["-f".to_string(), "mp4".to_string()]));

        // The sound alone: no picture is worked on.
        let mut sound = project.clone();
        sound.export.format = ExportFormat::Mp3;
        let plan = super::plan(&sound, &sources, &|_, _| None);
        let graph = &plan.args[plan.args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(!graph.contains("[v0]") && !graph.contains("drawtext"));
        assert!(graph.ends_with("concat=n=3:v=0:a=1[acl];[acl]anull[aout]"));
        assert!(plan.args.contains(&"libmp3lame".to_string()));
    }

    fn graph_of(plan: &Plan) -> &str {
        &plan.args[plan.args.iter().position(|a| a == "-filter_complex").unwrap() + 1]
    }

    #[test]
    fn transitions_overlap_the_clips_they_join() {
        let mut a = clip(ClipKind::File, "a.mp4", 0, 8000);
        a.speed = 2.0;
        a.transition = Some(Transition { kind: "fade".into(), ms: 1000 });
        let mut b = clip(ClipKind::File, "b.mp4", 0, 3000);
        // Longer than half of the clip after it: shortened to that.
        b.transition = Some(Transition { kind: "circle".into(), ms: 2000 });
        let mut c = clip(ClipKind::Image, "c.png", 0, 2000);
        // The last clip has nothing to give way to.
        c.transition = Some(Transition { kind: "zoom".into(), ms: 1000 });
        let mut project = EditProject { clips: vec![a, b, c], ..Default::default() };
        assert_eq!(project.overlaps(), vec![1.0, 1.0, 0.0]);
        assert_eq!(project.length(), 4.0 + 3.0 + 2.0 - 2.0);
        assert!(project.problem().is_none());
        let sources = [file((640, 360), true), file((640, 360), false), file((640, 360), false)];
        let plan = plan(&project, &sources, &|_, _| None);
        assert_eq!(plan.length, 7.0);
        let graph = graph_of(&plan);
        println!("{graph}");
        assert!(graph.contains("[v0][v1]xfade=transition=fade:duration=1:offset=3[vj1]"));
        assert!(graph.contains("[a0][a1]acrossfade=d=1[aj1]"));
        // The second blend starts a second before the joined two end: 4 + 3 - 1, less 1.
        assert!(graph.contains("[vj1][v2]xfade=transition=circleopen:duration=1:offset=5[vcat]"));
        assert!(graph.contains("[aj1][a2]acrossfade=d=1[acl]"));
        assert!(!graph.contains("concat"));

        // A straight cut among blends keeps the time base the next blend needs.
        project.clips[1].transition = None;
        project.clips[0].transition = Some(Transition { kind: "slideup".into(), ms: 500 });
        let plan = super::plan(&project, &sources, &|_, _| None);
        let graph = graph_of(&plan);
        assert!(graph.contains("[v0][v1]xfade=transition=slideup:duration=0.5:offset=3.5[vj1]"));
        assert!(graph.contains("[vj1][v2]concat=n=2:v=1:a=0,settb=1/30[vcat]"));
        assert!(graph.contains("[aj1][a2]concat=n=2:v=0:a=1[acl]"));
        assert_eq!(plan.length, 8.5);

        project.clips[0].transition = Some(Transition { kind: "spin".into(), ms: 500 });
        assert!(project.problem().unwrap().contains("transition"));
        for kind in TRANSITIONS {
            assert!(kind == "fade" || xfade_name(kind) != "fade", "{kind}");
        }
    }

    #[test]
    fn music_and_voice_are_mixed_under_the_clips_and_the_video_fades() {
        let project = EditProject {
            clips: vec![clip(ClipKind::File, "a.mp4", 0, 6000)],
            sounds: vec![
                SoundLayer { path: "D:\\song.mp3".into(), start_ms: 1000, end_ms: 4000, from_ms: 2000, volume: 0.5, fade_in_ms: 500, fade_out_ms: 1000 },
                // Runs past the end of the video: cut there.
                SoundLayer { path: "D:\\voice.m4a".into(), start_ms: 5000, end_ms: 9000, from_ms: 0, volume: 1.0, fade_in_ms: 0, fade_out_ms: 0 },
            ],
            fade_in_ms: 1000,
            // Longer than half the video: half of it.
            fade_out_ms: 4000,
            ..Default::default()
        };
        assert!(project.problem().is_none(), "{:?}", project.problem());
        let plan = plan(&project, &[file((640, 360), true)], &|_, _| None);
        let graph = graph_of(&plan);
        println!("{graph}");
        assert!(graph.contains("[1:a:0]asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,volume=0.5,afade=t=in:st=0:d=0.5,afade=t=out:st=2:d=1,adelay=delays=1000:all=1[s0]"));
        assert!(graph.contains("[2:a:0]asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,adelay=delays=5000:all=1[s1]"));
        assert!(graph.contains("[acl][s0][s1]amix=inputs=3:duration=first:dropout_transition=0:normalize=0[amix]"));
        assert!(graph.contains("[amix]afade=t=in:st=0:d=1,afade=t=out:st=3:d=3[aout]"));
        assert!(graph.contains("[vcat]fade=t=in:st=0:d=1,fade=t=out:st=3:d=3[vout]"));
        let args = plan.args.join(" ");
        assert!(args.contains("-ss 2 -t 3 -i D:\\song.mp3"), "{args}");
        assert!(args.contains("-ss 0 -t 1 -i D:\\voice.m4a"), "{args}");

        let mut wrong = project.clone();
        wrong.sounds[0].start_ms = 7000;
        wrong.sounds[0].end_ms = 8000;
        assert!(wrong.problem().unwrap().contains("Sound 1"));
        let mut wrong = project.clone();
        wrong.clips[0].kind = ClipKind::Sound;
        assert!(wrong.problem().unwrap().contains("sound track"));
        let mut wrong = project.clone();
        wrong.fade_in_ms = 20_000;
        assert!(wrong.problem().is_some());
    }

    #[test]
    fn fit_and_fill_scale_the_picture_into_the_frame() {
        let project = |fit| EditProject {
            clips: vec![clip(ClipKind::File, "a.mp4", 0, 1000)],
            canvas: Canvas { aspect: "1:1".into(), fit, background: "#ffffff".into() },
            export: ExportSettings { size: 480, fps: 25, format: ExportFormat::Mp4 },
            ..Default::default()
        };
        let graph = |fit| {
            let plan = plan(&project(fit), &[file((640, 360), false)], &|_, _| None);
            plan.args[plan.args.iter().position(|a| a == "-filter_complex").unwrap() + 1].clone()
        };
        assert!(graph(Fit::Fit).contains("pad=480:480:(ow-iw)/2:(oh-ih)/2:color=0xffffff"));
        assert!(graph(Fit::Fill).contains("scale=480:480:force_original_aspect_ratio=increase,crop=480:480"));
        assert!(graph(Fit::Fit).contains("[vcat]null[vout]"));
    }

    fn id(format: Option<&Value>) -> Option<&str> {
        format.and_then(|f| f.get("format_id")?.as_str())
    }

    #[test]
    fn a_site_stream_is_picked_at_the_size_asked_for() {
        let answer = json!({ "formats": [
            { "format_id": "sb0", "ext": "mhtml", "protocol": "mhtml", "vcodec": "none", "acodec": "none", "url": "https://v.test/sb" },
            { "format_id": "hls-360", "ext": "mp4", "protocol": "m3u8_native", "vcodec": "avc1", "acodec": "none", "width": 640, "height": 360, "url": "https://v.test/360.m3u8" },
            { "format_id": "hls-720", "ext": "mp4", "protocol": "m3u8_native", "vcodec": "avc1", "acodec": "none", "width": 1280, "height": 720, "url": "https://v.test/720.m3u8" },
            { "format_id": "dash-720", "ext": "mp4", "protocol": "https", "vcodec": "avc1", "acodec": "none", "width": 1280, "height": 720, "url": "https://v.test/720" },
            { "format_id": "hls-1080", "ext": "mp4", "protocol": "m3u8_native", "vcodec": "avc1", "acodec": "none", "width": 1920, "height": 1080, "url": "https://v.test/1080.m3u8" },
            { "format_id": "a-low", "ext": "m4a", "protocol": "https", "vcodec": "none", "acodec": "mp4a", "abr": 48.0, "url": "https://v.test/a48" },
            { "format_id": "a-high", "ext": "m4a", "protocol": "https", "vcodec": "none", "acodec": "mp4a", "abr": 128.0, "url": "https://v.test/a128",
              "http_headers": { "User-Agent": "Test/1.0" } },
        ]});
        let (picture, sound) = pick_streams(&answer, 720).unwrap();
        assert_eq!((id(Some(picture)), id(sound)), (Some("hls-720"), Some("a-high")));
        // Nothing large enough: the largest there is.
        assert_eq!(id(pick_streams(&answer, 2160).map(|p| p.0)), Some("hls-1080"));
        // An upright video's shorter side is its width.
        let upright = json!({ "formats": [
            { "format_id": "a", "ext": "mp4", "protocol": "https", "vcodec": "avc1", "acodec": "mp4a", "width": 720, "height": 1280, "url": "https://v.test/a" },
            { "format_id": "b", "ext": "mp4", "protocol": "https", "vcodec": "avc1", "acodec": "mp4a", "width": 1080, "height": 1920, "url": "https://v.test/b" },
        ]});
        let (picture, sound) = pick_streams(&upright, 720).unwrap();
        assert_eq!((id(Some(picture)), id(sound)), (Some("a"), None));

        let source = link_source(&answer, &clip(ClipKind::Link, "https://v.test/page", 30_000, 40_500), 720).unwrap();
        assert_eq!((source.video, source.audio, source.size), (Some(0), Some(1), Some((1280, 720))));
        assert_eq!(source.inputs[0].target, "https://v.test/720.m3u8");
        assert!(source.inputs[0].before.ends_with(&["-ss".into(), "30".into(), "-t".into(), "10.5".into()]));
        assert_eq!(source.inputs[1].before[..2], ["-headers".to_string(), "User-Agent: Test/1.0\r\n".to_string()]);
        assert!(link_source(&json!({ "formats": [{ "format_id": "x", "protocol": "mhtml", "url": "https://v.test" }] }), &clip(ClipKind::Link, "x", 0, 1000), 720).is_err());
    }

    #[test]
    fn what_ffmpeg_says_of_a_file_is_read() {
        let phone = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'D:\\phone.mp4':
  Duration: 00:01:02.50, start: 0.000000, bitrate: 17000 kb/s
  Stream #0:0[0x1](eng): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080, 16800 kb/s, 29.97 fps, 29.97 tbr, 90k tbn (default)
      Side data:
        displaymatrix: rotation of -90.00 degrees
  Stream #0:1[0x2](eng): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 192 kb/s (default)
At least one output file must be specified";
        assert_eq!(read_probe(phone), Probed { duration_ms: Some(62_500), size: Some((1080, 1920)), has_video: true, has_audio: true });
        let picture = "Input #0, png_pipe, from 'D:\\a.png':
  Duration: N/A, bitrate: N/A
  Stream #0:0: Video: png, rgba(pc, gbr/unknown/unknown), 800x600, 25 fps, 25 tbr, 25 tbn";
        assert_eq!(read_probe(picture), Probed { duration_ms: None, size: Some((800, 600)), has_video: true, has_audio: false });
        let song = "Input #0, mp3, from 'D:\\song.mp3':
  Duration: 00:03:10.00, start: 0.025057, bitrate: 320 kb/s
  Stream #0:0: Audio: mp3 (mp3float), 44100 Hz, stereo, fltp, 320 kb/s
  Stream #0:1: Video: mjpeg (Baseline), yuvj420p(pc, bt470bg/unknown/unknown), 500x500 [SAR 1:1 DAR 1:1], 90k tbr, 90k tbn (attached pic)";
        assert_eq!(read_probe(song), Probed { duration_ms: Some(190_000), size: None, has_video: false, has_audio: true });
    }

    #[test]
    fn zoom_reverse_freeze_and_a_video_over_the_video_are_in_the_graph() {
        let mut a = clip(ClipKind::File, "a.mp4", 0, 4000);
        a.motion = Some(Motion { from: View::default(), to: View { zoom: 2.0, x: 0.25, y: 0.5 } });
        a.reverse = true;
        let mut b = clip(ClipKind::File, "a.mp4", 1000, 3000);
        b.freeze = true;
        b.speed = 4.0;
        let project = EditProject {
            clips: vec![a, b],
            overlays: vec![VideoLayer {
                kind: ClipKind::File,
                source: "talk.mp4".into(),
                from_ms: 500,
                start_ms: 1000,
                end_ms: 3000,
                x: 0.75,
                y: 0.25,
                width: 0.4,
                volume: 0.5,
                muted: false,
                border: true,
            }],
            export: ExportSettings { size: 720, fps: 30, format: ExportFormat::Mp4 },
            canvas: Canvas { aspect: "16:9".into(), ..Default::default() },
            ..Default::default()
        };
        assert!(project.problem().is_none(), "{:?}", project.problem());
        // A frozen clip lasts as long as asked, whatever its speed.
        assert_eq!(project.length(), 6.0);
        let sources = vec![file((1280, 720), true), file((1280, 720), true), file((640, 360), true)];
        let plan = plan(&project, &sources, &|_, _| None);
        let graph = graph_of(&plan);
        // Played backwards, then moved: zoompan reads a picture twice the frame's size.
        assert!(graph.contains("format=yuv420p,reverse,scale=2560:1440,zoompan=z='(1)+(1)*clip(it/4,0,1)*clip(it/4,0,1)*(3-2*clip(it/4,0,1))'"), "{graph}");
        assert!(graph.contains("x='clip(((0.5)+(-0.25)*"), "{graph}");
        assert!(graph.contains(":d=1:s=1280x720:fps=30,setsar=1,tpad"), "{graph}");
        assert!(graph.contains("areverse"), "{graph}");
        // The frozen clip: its first picture held, without sound, read for a moment only.
        assert!(graph.contains("[1:v:0]trim=end_frame=1,setpts=(PTS-STARTPTS)/1,"), "{graph}");
        assert!(graph.contains("anullsrc=r=48000:cl=stereo,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,atrim=duration=2[a1]"), "{graph}");
        let probed = Probed { duration_ms: Some(9000), size: Some((1280, 720)), has_video: true, has_audio: true };
        assert_eq!(file_source(&project.clips[1], &probed, 30).inputs[0].before, ["-ss", "1", "-t", "1"]);
        // The video over the video: read from its own moment, laid over from 1s to 3s, its sound mixed in.
        let over = file_source(&project.overlays[0].as_clip(), &probed, 30);
        assert_eq!((over.inputs[0].before.as_slice(), over.inputs[0].target.as_str()), (["-ss", "0.5", "-t", "2"].map(String::from).as_slice(), "talk.mp4"));
        assert!(graph.contains("[2:v:0]setpts=PTS-STARTPTS,fps=30,scale=512:-2,setsar=1,pad=iw+8:ih+8:4:4:color=white,setpts=PTS+1/TB[pv0]"), "{graph}");
        assert!(graph.contains("[vcat][pv0]overlay=x=960-w/2:y=180-h/2:enable='between(t,1,3)':eof_action=pass[po0]"), "{graph}");
        assert!(graph.contains("[2:a:0]asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,volume=0.5,apad,atrim=duration=2,adelay=delays=1000:all=1[p0]"), "{graph}");
        assert!(graph.contains("[acl][p0]amix=inputs=2"), "{graph}");
        assert!(graph.contains("[po0]null[vout]"), "{graph}");

        // Too long to play backwards; zoomed too close; a picture-in-picture off the end.
        let mut long = project.clone();
        long.clips[0].end_ms = 11_000;
        assert!(long.problem().is_some_and(|p| p.contains("backwards")));
        let mut close = project.clone();
        close.clips[0].motion = Some(Motion { from: View { zoom: 0.5, x: 0.5, y: 0.5 }, to: View::default() });
        assert!(close.problem().is_some_and(|p| p.contains("zoom")));
        let mut late = project;
        late.overlays[0].start_ms = 9000;
        late.overlays[0].end_ms = 9500;
        assert!(late.problem().is_some_and(|p| p.contains("Picture-in-picture 1")));
    }

    #[test]
    fn captions_are_read_with_their_times() {
        // A site's rolling captions: each cue shows the line before again.
        // A cue's first line is a lone space, as YouTube writes it: not the end of the cue.
        let rolling = "WEBVTT\nKind: captions\n\n00:00:00.000 --> 00:00:02.000 align:start\n \nhello<00:00:00.500><c> world</c>\n\n\
            00:00:02.000 --> 00:00:02.010\nhello world\n\n\
            00:00:02.010 --> 00:00:04.000\nhello world\nhow<00:00:02.400><c> are</c><c> you</c>\n\n\
            00:00:04.000 --> 00:00:05.500\nhow are you\n";
        assert_eq!(
            read_captions(rolling, true),
            vec![
                Caption { start_ms: 0, end_ms: 2010, text: "hello world".into() },
                Caption { start_ms: 2010, end_ms: 4000, text: "how are you".into() },
            ]
        );
        let written = "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Two</i> lines &amp;\r\nof text\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000\r\n{\\an8}Up top\r\n";
        assert_eq!(
            read_captions(written, false),
            vec![
                Caption { start_ms: 1000, end_ms: 2500, text: "Two lines &\nof text".into() },
                Caption { start_ms: 3000, end_ms: 4000, text: "Up top".into() },
            ]
        );
        assert!(read_captions("not captions", false).is_empty());
    }

    #[test]
    fn a_finished_file_never_takes_the_name_of_another() {
        let dir = std::env::temp_dir().join(format!("rush-edit-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "Trip", "mp4"), dir.join("Trip.mp4"));
        std::fs::write(dir.join("Trip.mp4"), b"x").unwrap();
        std::fs::write(dir.join("Trip (2).mp4.part"), b"x").unwrap();
        assert_eq!(free_path(&dir, "Trip", "mp4"), dir.join("Trip (3).mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

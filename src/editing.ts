/* The Editor's project, as the page keeps it, and the sums both the page
 * and the timeline need. The engine renders the same project (its edit.rs):
 * the filters below are its filters, step for step, so what the preview
 * shows with CSS is what FFmpeg makes of it. */
import type { EditAspect, EditCaption, EditClip, EditImage, EditLook, EditMotion, EditProject, EditSound, EditText, EditVideoLayer, EditView } from "./api";

/** A clip as the page keeps it: what the engine renders, and what plays it here. */
export interface Item extends EditClip {
  id: string;
  title: string;
  /** A picture that stands for it: the site's, or a photo's own. */
  thumb: string | null;
  /** The streams the player reads (`api.previewUrl`); none where it cannot play this clip. */
  video: string | null;
  audio: string | null;
  /** The whole source's length in seconds; a photo can be shown for as long as wanted. */
  length: number;
  width: number | null;
  height: number | null;
  hasAudio: boolean;
}

export interface TextItem extends EditText {
  id: string;
  /** Laid over from a video's subtitles: "Remove captions" takes these away together. */
  caption?: boolean;
}

export interface StickerItem extends EditImage {
  id: string;
  name: string;
  stream: string | null;
}

/** Music or a voice-over under the video. */
export interface SoundItem extends EditSound {
  id: string;
  name: string;
  stream: string | null;
  /** The whole file's length in seconds. */
  length: number;
  /** Recorded here, rather than picked. */
  voice: boolean;
}

/** A video over the video (picture-in-picture): what is rendered, and what plays it here. */
export interface PipItem extends EditVideoLayer {
  id: string;
  title: string;
  thumb: string | null;
  /** The streams its player reads; none where it cannot play here. */
  video: string | null;
  audio: string | null;
  /** The whole source's length in seconds. */
  length: number;
  /** Its picture's width and height, where known. */
  size: [number, number] | null;
}

export interface Doc {
  name: string;
  items: Item[];
  texts: TextItem[];
  stickers: StickerItem[];
  sounds: SoundItem[];
  pips: PipItem[];
  canvas: EditProject["canvas"];
  export: EditProject["export"];
  fade_in_ms: number;
  fade_out_ms: number;
}

export const emptyDoc = (): Doc => ({
  name: "",
  items: [],
  texts: [],
  stickers: [],
  sounds: [],
  pips: [],
  canvas: { aspect: "source", fit: "blur", background: "#000000" },
  export: { size: 1080, fps: 30, format: "mp4" },
  fade_in_ms: 0,
  fade_out_ms: 0,
});

let made = 0;
export const newId = () => `e${Date.now().toString(36)}${(made++).toString(36)}`;

export const plainLook = (): EditLook => ({ filter: "", brightness: 1, contrast: 1, saturation: 1, warmth: 0 });

/** The longest a photo can be shown for, in seconds. */
export const PHOTO_LONGEST = 600;
/** The shortest clip, in seconds. */
export const SHORTEST = 0.1;
/** The longest a reversed clip lasts, in seconds (edit.rs's `REVERSE_LONGEST`). */
export const REVERSE_LONGEST = 10;
/** How long a freeze frame lasts when it is made, in seconds. */
export const FREEZE_SHOWN = 2;

/** The parts a clip has that older saved projects lack. */
export const clipDefaults = (): Pick<EditClip, "motion" | "reverse" | "freeze"> => ({ motion: null, reverse: false, freeze: false });

// ---------- looks ----------

type Step = ["brightness" | "contrast" | "saturate" | "sepia" | "grayscale" | "warmth", number];

/** The filters by name, as edit.rs's `preset`. */
export const FILTERS: Record<string, Step[]> = {
  vivid: [["contrast", 1.1], ["saturate", 1.4]],
  warm: [["sepia", 0.2], ["saturate", 1.2], ["warmth", 0.08]],
  cool: [["warmth", -0.1], ["contrast", 1.05], ["saturate", 0.95]],
  mono: [["grayscale", 1], ["contrast", 1.1]],
  noir: [["grayscale", 1], ["contrast", 1.45], ["brightness", 0.9]],
  vintage: [["sepia", 0.45], ["contrast", 0.9], ["saturate", 0.85], ["brightness", 1.05]],
  fade: [["contrast", 0.8], ["brightness", 1.1], ["saturate", 0.75]],
  drama: [["contrast", 1.3], ["saturate", 0.8], ["brightness", 0.95]],
};

/** The steps of a look, in the order they are applied: the filter, then the adjustments. */
function steps(look: EditLook): Step[] {
  const out: Step[] = [...(FILTERS[look.filter] ?? [])];
  if (Math.abs(look.brightness - 1) > 1e-6) out.push(["brightness", look.brightness]);
  if (Math.abs(look.contrast - 1) > 1e-6) out.push(["contrast", look.contrast]);
  if (Math.abs(look.saturation - 1) > 1e-6) out.push(["saturate", look.saturation]);
  if (Math.abs(look.warmth) > 1e-6) out.push(["warmth", look.warmth]);
  return out;
}

/** The id of the SVG filter that warms (or cools) by `t`; the page draws one for each in use. */
export const warmthId = (t: number) => `editor-warmth-${Math.round(t * 1000)}`;

/** Every warmth the looks use, so the page can draw their SVG filters. */
export function warmths(looks: EditLook[]): number[] {
  const all = new Set<number>();
  for (const look of looks) for (const [name, v] of steps(look)) if (name === "warmth") all.add(Math.round(v * 1000) / 1000);
  return [...all];
}

/** A look as CSS's `filter`; "none" for none. */
export function cssFilter(look: EditLook): string {
  const parts = steps(look).map(([name, v]) => (name === "warmth" ? `url(#${warmthId(v)})` : `${name}(${v})`));
  return parts.length ? parts.join(" ") : "none";
}

// ---------- the frame ----------

/** The frame's size, as edit.rs's `frame`: the shape asked for, its shorter side `short` pixels. */
export function frameSize(aspect: EditAspect, short: number, first: [number, number] | null): [number, number] {
  const ratios: Record<string, number> = { "9:16": 9 / 16, "1:1": 1, "4:5": 0.8, "16:9": 16 / 9 };
  const ratio = ratios[aspect] ?? (first && first[0] > 0 && first[1] > 0 ? first[0] / first[1] : 16 / 9);
  const even = (v: number) => Math.max(1, Math.round(v / 2)) * 2;
  return ratio >= 1 ? [even(short * ratio), even(short)] : [even(short), even(short / ratio)];
}

/** The first clip's picture size, turned as it plays. */
export function firstSize(doc: Doc): [number, number] | null {
  const first = doc.items[0];
  if (!first?.width || !first.height) return null;
  return first.rotate % 180 === 90 ? [first.height, first.width] : [first.width, first.height];
}

/** The blur behind a clip in "blur" fit, in the frame's pixels (edit.rs's `blur_radius`). */
export const blurRadius = (w: number, h: number) => Math.max(2, Math.floor(Math.min(w, h) / 12));

/** A line of text is this many times its letters' size from the next (edit.rs's `LINE_HEIGHT`). */
export const LINE_HEIGHT = 1.25;

/** How long a text takes to fade in or out (edit.rs's `fade_time`). */
export const fadeTime = (length: number) => Math.min(length / 3, 0.4);

export const FONTS: Record<EditText["font"], string> = {
  sans: "Arial, Helvetica, sans-serif",
  serif: "Georgia, 'Times New Roman', serif",
  mono: "Consolas, Menlo, monospace",
  display: "Impact, 'Arial Black', sans-serif",
  script: "'Segoe Script', 'Bradley Hand', cursive",
};

// ---------- time ----------

/** How long a clip lasts on the timeline, in seconds. */
export const lengthOf = (item: EditClip) => (item.end_ms - item.start_ms) / 1000 / (still(item) ? 1 : item.speed);

/** A photo, or a held frame: it lasts as long as it is asked to, whatever its speed. */
const still = (item: EditClip) => item.kind === "image" || item.freeze;

/** The transitions, as edit.rs's `TRANSITIONS`: each is one of FFmpeg's,
 *  drawn here by `blend` the way FFmpeg draws it. */
export const TRANSITIONS = ["fade", "black", "white", "wipeleft", "wiperight", "slideleft", "slideright", "slideup", "circle", "zoom"] as const;

/** How long each clip overlaps the next by its transition, in seconds, as
 *  edit.rs's `overlaps`: at most half of either clip. The last is 0. */
export function overlaps(items: EditClip[]): number[] {
  return items.map((item, i) => {
    const next = items[i + 1];
    const t = item.transition;
    if (!t || !next || !(TRANSITIONS as readonly string[]).includes(t.kind)) return 0;
    const asked = clamp(t.ms, 100, 3000) / 1000;
    return Math.floor(Math.min(asked, lengthOf(item) / 2, lengthOf(next) / 2) * 1000) / 1000;
  });
}

/** Where each clip starts on the timeline, and the whole length after them.
 *  A transition starts the next clip before this one ends. */
export function starts(items: EditClip[]): number[] {
  const over = overlaps(items);
  const out = [0];
  items.forEach((item, i) => out.push(out[i] + lengthOf(item) - over[i]));
  return out;
}

/** How long the whole timeline is, in seconds. */
export const totalOf = (items: EditClip[]) => starts(items)[items.length];

/** The transition under way at moment `t`: from clip `index` to the next, `p` of the way (0 to 1). */
export function transitionAt(items: EditClip[], t: number): { index: number; p: number; kind: string; length: number } | null {
  const over = overlaps(items);
  const at = starts(items);
  for (let i = 0; i < items.length - 1; i++) {
    if (over[i] > 0 && t >= at[i + 1] && t < at[i + 1] + over[i]) {
      return { index: i, p: (t - at[i + 1]) / over[i], kind: items[i].transition!.kind, length: over[i] };
    }
  }
  return null;
}

/** How much of the picture and sound shows at `t` (0 to 1): the whole video's fades. */
export function fadeLevel(doc: Pick<Doc, "fade_in_ms" | "fade_out_ms">, t: number, total: number): number {
  const fadeIn = Math.min(doc.fade_in_ms / 1000, total / 2);
  const fadeOut = Math.min(doc.fade_out_ms / 1000, total / 2);
  let level = 1;
  if (fadeIn > 0) level = Math.min(level, t / fadeIn);
  if (fadeOut > 0) level = Math.min(level, (total - t) / fadeOut);
  return clamp(level, 0, 1);
}

/** How loud a sound track is at `t`, its own fades and volume included, as edit.rs mixes it. */
export function soundGain(sound: EditSound, t: number, total: number): number {
  const start = sound.start_ms / 1000;
  const end = Math.min(sound.end_ms / 1000, total);
  if (t < start || t >= end) return 0;
  const span = end - start;
  const fadeIn = Math.min(sound.fade_in_ms / 1000, span);
  const fadeOut = Math.min(sound.fade_out_ms / 1000, span);
  let gain = sound.volume;
  if (fadeIn > 0) gain *= Math.min(1, (t - start) / fadeIn);
  if (fadeOut > 0) gain *= Math.min(1, (end - t) / fadeOut);
  return gain;
}

/** The clip playing at moment `t`, and how far into it. */
export function clipAt(items: EditClip[], t: number): { index: number; offset: number } | null {
  if (items.length === 0) return null;
  const at = starts(items);
  for (let i = 0; i < items.length; i++) {
    if (t < at[i + 1] - 1e-6) return { index: i, offset: Math.max(0, t - at[i]) };
  }
  const last = items.length - 1;
  return { index: last, offset: lengthOf(items[last]) };
}

/** Where in its source a clip is at `offset` seconds into it: a held frame
 *  stays on its first moment, a reversed clip runs back from its end. */
export function sourceTime(item: EditClip, offset: number): number {
  if (item.freeze) return item.start_ms / 1000;
  if (item.kind === "image") return item.start_ms / 1000 + offset;
  if (item.reverse) return Math.max(item.start_ms / 1000, item.end_ms / 1000 - offset * item.speed);
  return item.start_ms / 1000 + offset * item.speed;
}

// ---------- zoom and pan ----------

/** The moves offered, each a pair of views; `strength` is how close the closer view is. */
export const MOTIONS = ["zoomin", "zoomout", "panleft", "panright", "panup", "pandown"] as const;
export type MotionName = (typeof MOTIONS)[number];

export function motionOf(name: MotionName, strength: number): EditMotion {
  const z = clamp(strength, 1.05, 3);
  const whole: EditView = { zoom: 1, x: 0.5, y: 0.5 };
  const close: EditView = { zoom: z, x: 0.5, y: 0.5 };
  // A pan goes from one edge of what the closer view can reach to the other.
  const reach = (1 - 1 / z) / 2;
  const at = (x: number, y: number): EditView => ({ zoom: z, x, y });
  switch (name) {
    case "zoomin":
      return { from: whole, to: close };
    case "zoomout":
      return { from: close, to: whole };
    case "panleft":
      return { from: at(0.5 + reach, 0.5), to: at(0.5 - reach, 0.5) };
    case "panright":
      return { from: at(0.5 - reach, 0.5), to: at(0.5 + reach, 0.5) };
    case "panup":
      return { from: at(0.5, 0.5 + reach), to: at(0.5, 0.5 - reach) };
    default:
      return { from: at(0.5, 0.5 - reach), to: at(0.5, 0.5 + reach) };
  }
}

/** Which offered move a clip has, and how strong, if it has one of them. */
export function motionName(motion: EditMotion | null): { name: MotionName; strength: number } | null {
  if (!motion) return null;
  const strength = Math.max(motion.from.zoom, motion.to.zoom);
  const same = (a: EditMotion) => (["from", "to"] as const).every((k) => (["zoom", "x", "y"] as const).every((p) => Math.abs(a[k][p] - motion[k][p]) < 1e-3));
  const name = MOTIONS.find((n) => same(motionOf(n, strength)));
  return name ? { name, strength } : null;
}

/** The view `p` of the way through a clip (0 to 1), eased in and out as edit.rs's `motion_steps`. */
export function viewAt(motion: EditMotion, p: number): EditView {
  const k = clamp(p, 0, 1);
  const e = k * k * (3 - 2 * k);
  const mix = (a: number, b: number) => a + (b - a) * e;
  return { zoom: mix(motion.from.zoom, motion.to.zoom), x: mix(motion.from.x, motion.to.x), y: mix(motion.from.y, motion.to.y) };
}

/** The part of a `w` by `h` frame a view shows: its left, top and zoom, kept inside the frame (as zoompan does). */
export function viewBox(view: EditView, w: number, h: number): { left: number; top: number; zoom: number } {
  const zoom = Math.max(1, view.zoom);
  const vw = w / zoom;
  const vh = h / zoom;
  return { zoom, left: clamp(view.x * w - vw / 2, 0, w - vw), top: clamp(view.y * h - vh / 2, 0, h - vh) };
}

// ---------- captions ----------

/** A video's subtitles as text over the clips that play it: each line where
 *  its words are heard, at the clip's speed, cut to the clip. Reversed and
 *  held clips get none. */
export function captionTexts(items: EditClip[], source: string, lines: EditCaption[]): Omit<TextItem, "id">[] {
  const at = starts(items);
  const out: Omit<TextItem, "id">[] = [];
  items.forEach((item, i) => {
    if (item.kind !== "link" || item.source !== source || item.reverse || item.freeze) return;
    for (const line of lines) {
      const s = Math.max(line.start_ms, item.start_ms);
      const e = Math.min(line.end_ms, item.end_ms);
      if (e - s < 150) continue;
      const from = at[i] + (s - item.start_ms) / 1000 / item.speed;
      const to = at[i] + (e - item.start_ms) / 1000 / item.speed;
      out.push({
        caption: true,
        text: line.text,
        start_ms: Math.round(from * 1000),
        end_ms: Math.round(Math.min(to, at[i + 1]) * 1000),
        x: 0.5,
        y: 0.84,
        size: 0.045,
        color: "#ffffff",
        background: "#000000",
        font: "sans",
        bold: true,
        fade: false,
      });
    }
  });
  return out;
}

/** "1:02:03.5" or "2:03.5": a moment, to a tenth of a second. */
export function stamp(seconds: number): string {
  const tenths = Math.max(0, Math.round(seconds * 10));
  const whole = Math.floor(tenths / 10);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = `${String(whole % 60).padStart(2, "0")}.${tenths % 10}`;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** Reads a typed moment: "1:02:03.5", "2:03" or plain seconds. */
export function readStamp(text: string): number | null {
  const parts = text.trim().replace(/,/g, ".").split(":");
  if (parts.length === 0 || parts.length > 3 || parts.some((p) => !/^\d+(\.\d*)?$/.test(p.trim()))) return null;
  return parts.reduce((total, part) => total * 60 + Number(part), 0);
}

export const clamp = (value: number, low: number, high: number) => Math.min(Math.max(value, low), high);

// ---------- transitions, drawn ----------

const smooth = (from: number, to: number, x: number) => {
  const k = clamp((x - from) / (to - from), 0, 1);
  return k * k * (3 - 2 * k);
};

/** Draws two whole frames, `from` giving way to `to`, `p` of the way, as
 *  FFmpeg's xfade draws that transition (its "progress" runs the other way,
 *  from 1 to 0). Either frame may be missing: the background shows instead. */
export function blend(ctx: CanvasRenderingContext2D, kind: string, p: number, from: CanvasImageSource | null, to: CanvasImageSource | null, w: number, h: number) {
  const progress = 1 - p;
  const put = (image: CanvasImageSource | null, x = 0, y = 0, alpha = 1, scale = 1) => {
    if (!image || alpha <= 0) return;
    ctx.globalAlpha = Math.min(1, alpha);
    ctx.drawImage(image, x + (w - w * scale) / 2, y + (h - h * scale) / 2, w * scale, h * scale);
    ctx.globalAlpha = 1;
  };
  const inside = (draw: () => void, shape: () => void) => {
    ctx.save();
    ctx.beginPath();
    shape();
    ctx.clip();
    draw();
    ctx.restore();
  };
  switch (kind) {
    case "black":
    case "white":
      // Down to the colour quickly, then up out of it slowly.
      ctx.fillStyle = kind === "black" ? "#000000" : "#ffffff";
      ctx.fillRect(0, 0, w, h);
      put(to, 0, 0, (1 - progress) * (1 - smooth(0.2, 1, progress)));
      put(from, 0, 0, progress * smooth(0.8, 1, progress));
      break;
    case "wipeleft":
      put(from);
      inside(() => put(to), () => ctx.rect(w * progress, 0, w * p, h));
      break;
    case "wiperight":
      put(from);
      inside(() => put(to), () => ctx.rect(0, 0, w * p, h));
      break;
    case "slideleft":
      put(from, -w * p);
      put(to, w * progress);
      break;
    case "slideright":
      put(from, w * p);
      put(to, -w * progress);
      break;
    case "slideup":
      put(from, 0, -h * p);
      put(to, 0, h * progress);
      break;
    case "circle":
      put(from);
      inside(() => put(to), () => ctx.arc(w / 2, h / 2, (Math.hypot(w, h) / 2) * p * 1.3, 0, Math.PI * 2));
      break;
    case "zoom": {
      // Into the middle of the first over the first half, then across to the second.
      const zoom = smooth(0.5, 1, progress);
      put(from, 0, 0, 1, Math.min(40, 1 / Math.max(zoom, 0.025)));
      put(to, 0, 0, 1 - smooth(0, 0.5, progress));
      break;
    }
    default:
      put(from);
      put(to, 0, 0, p);
  }
}

// ---------- what is rendered ----------

/** The project the engine renders, without what only the page needs. */
export function toProject(doc: Doc, fallbackName: string): EditProject {
  const total = totalOf(doc.items);
  const totalMs = Math.round(total * 1000);
  return {
    name: doc.name.trim() || fallbackName,
    clips: doc.items.map(({ kind, source, start_ms, end_ms, speed, volume, muted, rotate, flip_h, flip_v, look, transition, motion, reverse, freeze }) => ({
      kind,
      source,
      start_ms: Math.round(start_ms),
      end_ms: Math.round(end_ms),
      speed,
      volume,
      muted,
      rotate,
      flip_h,
      flip_v,
      look,
      transition,
      motion,
      reverse,
      freeze,
    })),
    // What starts after the video ends is left out; what runs past it is cut at its end.
    texts: doc.texts
      .filter((x) => x.text.trim() && x.start_ms < totalMs)
      .map(({ id: _, caption: __, ...text }) => ({ ...text, start_ms: Math.round(text.start_ms), end_ms: Math.round(Math.min(text.end_ms, totalMs)) })),
    images: doc.stickers
      .filter((x) => x.start_ms < totalMs)
      .map(({ path, start_ms, end_ms, x, y, width, opacity }) => ({ path, start_ms: Math.round(start_ms), end_ms: Math.round(Math.min(end_ms, totalMs)), x, y, width, opacity })),
    sounds: doc.sounds
      .filter((x) => x.start_ms < totalMs - 100)
      .map(({ path, start_ms, end_ms, from_ms, volume, fade_in_ms, fade_out_ms }) => ({
        path,
        start_ms: Math.round(start_ms),
        end_ms: Math.round(Math.min(end_ms, totalMs)),
        from_ms: Math.round(from_ms),
        volume,
        fade_in_ms: Math.round(fade_in_ms),
        fade_out_ms: Math.round(fade_out_ms),
      })),
    overlays: doc.pips
      .filter((x) => x.start_ms < totalMs - 100)
      .map(({ kind, source, from_ms, start_ms, end_ms, x, y, width, volume, muted, border }) => ({
        kind,
        source,
        from_ms: Math.round(from_ms),
        start_ms: Math.round(start_ms),
        end_ms: Math.round(Math.min(end_ms, totalMs)),
        x,
        y,
        width,
        volume,
        muted,
        border,
      })),
    canvas: doc.canvas,
    export: doc.export,
    fade_in_ms: Math.round(doc.fade_in_ms),
    fade_out_ms: Math.round(doc.fade_out_ms),
  };
}

// ---------- saved projects ----------

/** A project as it was saved, with what a project saved before a part
 *  existed given that part's default. The streams it played from are gone
 *  with the app that made them: the page opens them again (Editor.tsx). */
export function readDoc(saved: unknown): Doc {
  const raw = (saved && typeof saved === "object" ? saved : {}) as Partial<Doc>;
  const empty = emptyDoc();
  return {
    ...empty,
    ...raw,
    items: (raw.items ?? []).map((x) => ({ ...clipDefaults(), ...x })),
    texts: raw.texts ?? [],
    stickers: raw.stickers ?? [],
    sounds: raw.sounds ?? [],
    pips: raw.pips ?? [],
    canvas: { ...empty.canvas, ...raw.canvas },
    export: { ...empty.export, ...raw.export },
  };
}

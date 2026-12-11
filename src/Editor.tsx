/* The Editor page: clips from video links and from videos and photos on
 * this computer, laid on one timeline, trimmed, split, sped up, turned and
 * coloured, joined by transitions, with text and stickers over them and
 * music or a recorded voice-over under them, then exported as one file.
 *
 * The edit is data (a `Doc`, editing.ts); the engine renders it with FFmpeg
 * (edit.rs). Nothing is downloaded to play it: the player reads each video
 * a piece at a time through the app (clip.rs), and the preview is drawn on
 * a canvas with the same steps the render takes, as near as a page can. */
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type PointerEvent as ReactPointerEvent } from "react";
import { ImagePlus, Scissors } from "lucide-react";
import { api, looksLikeUrl, type EditMedia, type MediaInfo } from "./api";
import { EditorInspector, type Tab } from "./EditorPanels";
import { EditorTimeline } from "./EditorTimeline";
import {
  blend,
  blurRadius,
  clamp,
  clipAt,
  clipDefaults,
  cssFilter,
  emptyDoc,
  fadeLevel,
  fadeTime,
  firstSize,
  FONTS,
  frameSize,
  LINE_HEIGHT,
  lengthOf,
  newId,
  overlaps,
  PHOTO_LONGEST,
  plainLook,
  soundGain,
  sourceTime,
  stamp,
  starts,
  totalOf,
  transitionAt,
  warmthId,
  warmths,
  type Doc,
  type Item,
  type SoundItem,
  type StickerItem,
  type TextItem,
} from "./editing";
import { t as tr } from "./i18n";
import type { Nav } from "./views";

/** A video sent here from another page: its link, and what is already known of it. */
export interface EditorStart {
  url: string;
  info?: MediaInfo;
}

/** What is selected: a clip, a text, a sticker, a sound track, or the
 *  joint after a clip (`id`: that clip's), where its transition is chosen. */
export type Selection = { kind: "clip" | "text" | "sticker" | "sound" | "joint"; id: string } | null;

/** A voice-over being recorded: asking for the microphone, recording from
 *  `from` on the timeline, or being kept. */
export type Voice = { phase: "asking" | "on" | "saving"; from: number } | null;

/** How a change is made: a function of the edit as it is. `key`: changes
 *  with the same key in quick succession (a drag, a slider) are undone as one. */
export type Change = (make: (doc: Doc) => Doc, key?: string) => void;

interface History {
  doc: Doc;
  past: Doc[];
  future: Doc[];
}

/** What the editor has open, kept while another page shows. */
let kept: { history: History; at: number; sel: Selection; tab: Tab } | null = null;

/** How long a photo is shown for when it is added, in seconds. */
const PHOTO_SHOWN = 3;
/** How long a linked video's clip is when it is added, at most: the rest is a drag away. */
const FIRST_PART = 30;

export function EditorView(props: {
  /** The usual quality: what a part downloaded on its own is fetched at. */
  quality: string;
  go: (nav: Nav) => void;
  start: EditorStart | null;
  onStarted: () => void;
}) {
  const text = tr.editor;

  // ---------- the edit, and its undo ----------
  const [history, setHistory] = useState<History>(kept?.history ?? { doc: emptyDoc(), past: [], future: [] });
  const doc = history.doc;
  const docRef = useRef(doc);
  docRef.current = doc;
  const lastKey = useRef<{ key: string; at: number } | null>(null);
  const change: Change = useCallback((make, key) => {
    const at = performance.now();
    const merge = !!key && lastKey.current?.key === key && at - lastKey.current.at < 1200;
    lastKey.current = key ? { key, at } : null;
    setHistory((now) => {
      const next = make(now.doc);
      if (next === now.doc) return now;
      return { doc: next, past: merge ? now.past : [...now.past.slice(-99), now.doc], future: [] };
    });
  }, []);
  const undo = useCallback(() => {
    lastKey.current = null;
    setHistory((now) => (now.past.length ? { doc: now.past[now.past.length - 1], past: now.past.slice(0, -1), future: [now.doc, ...now.future] } : now));
  }, []);
  const redo = useCallback(() => {
    lastKey.current = null;
    setHistory((now) => (now.future.length ? { doc: now.future[0], past: [...now.past, now.doc], future: now.future.slice(1) } : now));
  }, []);

  const [sel, setSel] = useState<Selection>(kept?.sel ?? null);
  const [tab, setTab] = useState<Tab>(kept?.tab ?? "clip");
  const [link, setLink] = useState("");
  const [opening, setOpening] = useState(0);
  const [error, setError] = useState<string | null>(null);
  /** The playhead as the page shows it; `now` holds it to the moment. */
  const [t, setT] = useState(kept?.at ?? 0);
  const now = useRef(kept?.at ?? 0);
  const [playing, setPlaying] = useState(false);
  /** Streams the player could not play: their clips are shown by their picture. */
  const [broken, setBroken] = useState<Set<string>>(() => new Set());
  const brokenRef = useRef(broken);
  brokenRef.current = broken;

  const total = useMemo(() => totalOf(doc.items), [doc.items]);
  const [fw, fh] = frameSize(doc.canvas.aspect, doc.export.size, firstSize(doc));

  useEffect(() => {
    kept = { history, at: now.current, sel, tab };
  }, [history, sel, tab, t]);

  // What was selected and then deleted (or undone away) is no longer selected.
  useEffect(() => {
    if (!sel) return;
    const there =
      sel.kind === "clip" ? doc.items : sel.kind === "joint" ? doc.items.slice(0, -1) : sel.kind === "text" ? doc.texts : sel.kind === "sound" ? doc.sounds : doc.stickers;
    if (!there.some((x) => x.id === sel.id)) setSel(null);
  }, [doc, sel]);

  // ---------- adding ----------
  /** Where a new clip goes: after the selected one, else at the end. */
  const placeFor = (d: Doc) => {
    const i = sel?.kind === "clip" ? d.items.findIndex((x) => x.id === sel.id) : -1;
    return i < 0 ? d.items.length : i + 1;
  };

  const addItems = useCallback(
    (items: Item[]) => {
      if (items.length === 0) return;
      change((d) => {
        const at = placeFor(d);
        return {
          ...d,
          name: d.name || items[0].title.replace(/\.[^.]+$/, ""),
          items: [...d.items.slice(0, at), ...items, ...d.items.slice(at)],
        };
      });
      setSel({ kind: "clip", id: items[items.length - 1].id });
      setTab("clip");
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [change, sel],
  );

  const addLink = useCallback(
    async (address: string, known?: MediaInfo) => {
      const url = address.trim();
      if (!url) return;
      setError(null);
      setOpening((n) => n + 1);
      try {
        const found = await api.clipSource(url);
        const length = found.info.duration ?? 0;
        addItems([
          {
            id: newId(),
            kind: "link",
            source: url,
            start_ms: 0,
            end_ms: Math.round(Math.min(length, FIRST_PART) * 1000),
            speed: 1,
            volume: 1,
            muted: false,
            rotate: 0,
            flip_h: false,
            flip_v: false,
            look: plainLook(),
            transition: null,
            ...clipDefaults(),
            title: found.info.title || known?.title || url,
            thumb: found.info.thumbnail ?? known?.thumbnail ?? null,
            video: found.video,
            audio: found.audio,
            length,
            width: found.info.width ?? null,
            height: found.info.height ?? null,
            hasAudio: true,
          },
        ]);
        setLink("");
      } catch (why) {
        setError(text.failed(String(why)));
      } finally {
        setOpening((n) => n - 1);
      }
    },
    [addItems, text],
  );

  /** Puts a sound file under the video from the playhead (from the start
   *  if the playhead is at the end), for as long as it lasts or the video does. */
  const addSound = useCallback(
    (media: EditMedia) => {
      const id = newId();
      change((d) => {
        const total = totalOf(d.items);
        if (total <= 0) return d;
        const length = (media.duration_ms ?? 0) / 1000;
        const start = now.current < total - 0.2 ? now.current : 0;
        const item: SoundItem = {
          id,
          name: media.name,
          stream: media.stream,
          length,
          voice: false,
          path: media.path,
          start_ms: Math.round(start * 1000),
          end_ms: Math.round(Math.min(start + (length || total), total) * 1000),
          from_ms: 0,
          volume: 1,
          fade_in_ms: 0,
          fade_out_ms: 0,
        };
        return { ...d, sounds: [...d.sounds, item] };
      });
      setSel({ kind: "sound", id });
      setTab("sound");
    },
    [change],
  );

  async function addMusic() {
    const path = await api.pickAnyFile(text.sound.pickTitle).catch(() => null);
    if (!path) return;
    setError(null);
    try {
      const media = await api.editMedia(path);
      if (!media.has_audio) throw text.sound.noSound;
      addSound(media);
    } catch (why) {
      setError(text.fileFailed(path.split(/[\\/]/).pop() ?? path, String(why)));
    }
  }

  async function addFiles() {
    const paths = await api.pickFiles(text.pickTitle).catch(() => [] as string[]);
    if (paths.length === 0) return;
    setError(null);
    setOpening((n) => n + 1);
    const items: Item[] = [];
    const sounds: EditMedia[] = [];
    const problems: string[] = [];
    for (const path of paths) {
      try {
        const media = await api.editMedia(path);
        // Music picked with the videos goes under them.
        if (media.kind === "sound") {
          sounds.push(media);
          continue;
        }
        const photo = media.kind === "image";
        items.push({
          id: newId(),
          kind: media.kind,
          source: media.path,
          start_ms: 0,
          end_ms: photo ? PHOTO_SHOWN * 1000 : (media.duration_ms ?? 0),
          speed: 1,
          volume: 1,
          muted: false,
          rotate: 0,
          flip_h: false,
          flip_v: false,
          look: plainLook(),
          transition: null,
          ...clipDefaults(),
          title: media.name,
          thumb: photo && media.stream ? api.previewUrl(media.stream) : null,
          video: media.stream,
          audio: null,
          length: photo ? PHOTO_LONGEST : (media.duration_ms ?? 0) / 1000,
          width: media.width,
          height: media.height,
          hasAudio: media.has_audio,
        });
      } catch (why) {
        problems.push(text.fileFailed(path.split(/[\\/]/).pop() ?? path, String(why)));
      }
    }
    setOpening((n) => n - 1);
    addItems(items.filter((x) => x.end_ms > 0));
    if (sounds.length && docRef.current.items.length === 0 && items.length === 0) problems.push(text.sound.needVideo);
    else sounds.forEach(addSound);
    if (problems.length) setError(problems.join("\n"));
  }

  // A video sent from Home is added straight away.
  useEffect(() => {
    if (!props.start) return;
    void addLink(props.start.url, props.start.info);
    props.onStarted();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.start]);

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!looksLikeUrl(link) || !link.trim().toLowerCase().startsWith("http")) {
      setError(text.link.notALink);
      return;
    }
    void addLink(link);
  }

  // ---------- the preview ----------
  const stageRef = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const videos = useRef(new Map<string, HTMLVideoElement>());
  const sounds = useRef(new Map<string, HTMLAudioElement>());
  const pictures = useRef(new Map<string, HTMLImageElement>());
  /** The frame's size on screen. */
  const [box, setBox] = useState({ w: 0, h: 0 });
  const [stageSize, setStageSize] = useState({ w: 0, h: 0 });

  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const watch = new ResizeObserver(([entry]) => setStageSize({ w: entry.contentRect.width, h: entry.contentRect.height }));
    watch.observe(stage);
    return () => watch.disconnect();
  }, [doc.items.length > 0]);

  useEffect(() => {
    const scale = Math.min(stageSize.w / fw, stageSize.h / fh);
    setBox(scale > 0 ? { w: Math.floor(fw * scale), h: Math.floor(fh * scale) } : { w: 0, h: 0 });
  }, [stageSize, fw, fh]);

  /** A picture by its address, loaded once; drawn again when it arrives. */
  const picture = useCallback((url: string): HTMLImageElement | null => {
    let img = pictures.current.get(url);
    if (!img) {
      img = new Image();
      img.referrerPolicy = "no-referrer";
      img.onload = () => draw();
      img.src = url;
      pictures.current.set(url, img);
    }
    return img.complete && img.naturalWidth > 0 ? img : null;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** The player of a clip, if it can be played here. */
  const mediaOf = useCallback((item: Item) => {
    const v = item.kind !== "image" && item.video && !brokenRef.current.has(item.video) ? (videos.current.get(item.video) ?? null) : null;
    const a = v && item.audio && !brokenRef.current.has(item.audio) ? (sounds.current.get(item.audio) ?? null) : null;
    return { v, a };
  }, []);

  /** What a clip shows now: its player's frame where it plays here, else its own picture. */
  const sourceFor = useCallback(
    (item: Item, player: HTMLVideoElement | null): Shown | null => {
      if (player && player.readyState >= 2 && player.videoWidth > 0) return { image: player, w: player.videoWidth, h: player.videoHeight };
      const img = item.thumb ? picture(item.thumb) : null;
      return img ? { image: img, w: img.naturalWidth, h: img.naturalHeight } : null;
    },
    [picture],
  );

  /** The last frame of a clip that gave way to the next while sharing its
   *  player (two parts of one video): the transition shows it held still. */
  const held = useRef<{ id: string; shown: Shown } | null>(null);
  const holdFrame = (item: Item, player: HTMLVideoElement | null) => {
    if (!player || player.readyState < 2 || player.videoWidth === 0) return;
    const copy = document.createElement("canvas");
    copy.width = player.videoWidth;
    copy.height = player.videoHeight;
    copy.getContext("2d")?.drawImage(player, 0, 0);
    held.current = { id: item.id, shown: { image: copy, w: copy.width, h: copy.height } };
  };

  /** Two spare canvases a transition draws its two frames on. */
  const spares = useRef<HTMLCanvasElement[]>([]);
  const spare = (n: number, w: number, h: number) => {
    const canvas = (spares.current[n] ??= document.createElement("canvas"));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    return canvas;
  };

  /** Covers the frame, text and stickers included, as the whole video fades in and out. */
  const fadeRef = useRef<HTMLDivElement>(null);

  /** Paints the frame at the playhead: the clip's picture, turned, coloured
   *  and fitted as the render does; two of them blended during a transition. */
  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const d = docRef.current;
    const W = canvas.width;
    const H = canvas.height;
    if (fadeRef.current) fadeRef.current.style.opacity = String(1 - fadeLevel(d, now.current, totalOf(d.items)));
    const spot = clipAt(d.items, now.current);
    if (!spot || W === 0) {
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.fillStyle = d.canvas.background;
      ctx.fillRect(0, 0, W, H);
      return;
    }
    const item = d.items[spot.index];
    const player = mediaOf(item).v;
    const shown = sourceFor(item, player);
    const turn = transitionAt(d.items, now.current);
    if (!turn) {
      paintClip(ctx, W, H, d, item, shown);
      return;
    }
    // The clip giving way plays on in its own player, if it has one of its
    // own; one sharing this clip's player shows the frame it was left on,
    // else its picture. One that cannot play here shows its card, as it does alone.
    const before = d.items[turn.index];
    const beforePlayer = mediaOf(before).v;
    const gone =
      beforePlayer && beforePlayer !== player ? sourceFor(before, beforePlayer) : held.current?.id === before.id ? held.current.shown : sourceFor(before, null);
    const shownAlone = !!gone || !beforePlayer;
    const from = spare(0, W, H);
    const to = spare(1, W, H);
    if (shownAlone) paintClip(from.getContext("2d")!, W, H, d, before, gone);
    paintClip(to.getContext("2d")!, W, H, d, item, shown);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.filter = "none";
    ctx.fillStyle = d.canvas.background;
    ctx.fillRect(0, 0, W, H);
    blend(ctx, turn.kind, turn.p, shownAlone ? from : null, to, W, H);
  }, [mediaOf, sourceFor]);

  // The canvas has as many pixels as the screen shows of it.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(box.w * ratio);
    canvas.height = Math.round(box.h * ratio);
    draw();
  }, [box, draw]);

  // ---------- playing ----------
  const playingRef = useRef(false);
  const active = useRef<{ index: number; id: string; wall: number; base: number } | null>(null);
  /** The player of the clip giving way to the active one, while a transition lasts. */
  const leaving = useRef<{ player: HTMLVideoElement; until: number } | null>(null);
  /** A voice-over being recorded: the clips play without sound meanwhile. */
  const recording = useRef<{ recorder: MediaRecorder; stream: MediaStream; chunks: Blob[]; from: number; wall: number } | null>(null);
  const voices = useRef(new Map<string, HTMLAudioElement>());
  const frame = useRef(0);
  const shownAt = useRef(0);

  /** Readies clip `index` at `offset` seconds into it, playing or not; every
   *  other player stops, but for the clip before it while it gives way. */
  const cue = useCallback(
    (index: number, offset: number, play: boolean) => {
      const d = docRef.current;
      const item = d.items[index];
      if (!item) return;
      const { v, a } = mediaOf(item);
      const over = overlaps(d.items);
      const before = index > 0 && offset < over[index - 1] ? d.items[index - 1] : null;
      const beforePlayer = before ? mediaOf(before).v : null;
      const away = beforePlayer && beforePlayer !== v ? beforePlayer : null;
      for (const el of [...videos.current.values(), ...sounds.current.values()]) if (el !== v && el !== a && el !== away && !el.paused) el.pause();
      const at = sourceTime(item, offset);
      for (const el of [v, a]) {
        if (!el) continue;
        if (Math.abs(el.currentTime - at) > 0.05) el.currentTime = at;
        el.playbackRate = item.speed;
        el.preservesPitch = true;
      }
      const hush = !!recording.current;
      if (v) {
        v.muted = hush || item.muted || !!a || item.volume === 0;
        v.volume = Math.min(1, item.volume);
      }
      if (a) {
        a.muted = hush || item.muted || item.volume === 0;
        a.volume = Math.min(1, item.volume);
      }
      if (away && before) {
        // Where the clip before is while the two overlap; heard no more, as the new one takes over.
        const was = sourceTime(before, lengthOf(before) - over[index - 1] + offset);
        if (Math.abs(away.currentTime - was) > 0.05) away.currentTime = was;
        away.playbackRate = before.speed;
        away.muted = true;
        if (play) void away.play().catch(() => {});
        else away.pause();
      }
      leaving.current = away ? { player: away, until: over[index - 1] } : null;
      active.current = { index, id: item.id, wall: performance.now(), base: offset };
      if (play) {
        void v?.play().catch(() => {});
        void a?.play().catch(() => {});
      } else {
        v?.pause();
        a?.pause();
      }
    },
    [mediaOf],
  );

  /** Plays each sound track that is under the playhead, from its place, as loud as it is there. */
  const syncSounds = useCallback((play: boolean) => {
    const d = docRef.current;
    const t = now.current;
    const total = totalOf(d.items);
    const level = fadeLevel(d, t, total);
    for (const sound of d.sounds) {
      const el = voices.current.get(sound.id);
      if (!el) continue;
      const start = sound.start_ms / 1000;
      const under = play && !recording.current && t >= start && t < Math.min(sound.end_ms / 1000, total);
      if (!under) {
        if (!el.paused) el.pause();
        continue;
      }
      const at = sound.from_ms / 1000 + (t - start);
      if (el.paused) {
        el.currentTime = at;
        void el.play().catch(() => {});
      } else if (Math.abs(el.currentTime - at) > 0.3) el.currentTime = at;
      el.volume = clamp(soundGain(sound, t, total) * level, 0, 1);
    }
  }, []);

  const stop = useCallback(() => {
    playingRef.current = false;
    setPlaying(false);
    cancelAnimationFrame(frame.current);
    for (const el of [...videos.current.values(), ...sounds.current.values(), ...voices.current.values()]) el.pause();
    leaving.current = null;
    // Stopping the video stops a recording with it.
    if (recording.current?.recorder.state === "recording") recording.current.recorder.stop();
    setT(now.current);
  }, []);

  const loop = useCallback(() => {
    if (!playingRef.current) return;
    const d = docRef.current;
    const at = starts(d.items);
    let act = active.current;
    if (!act || d.items[act.index]?.id !== act.id) {
      // The edit changed under the playhead: carry on from where it is.
      const spot = clipAt(d.items, now.current);
      if (!spot) return stop();
      cue(spot.index, spot.offset, true);
      act = active.current!;
    }
    const item = d.items[act.index];
    const { v, a } = mediaOf(item);
    // A video keeps time by its player; a photo, or a clip that cannot play here, by the clock.
    const offset = v ? (v.currentTime - item.start_ms / 1000) / item.speed : act.base + (performance.now() - act.wall) / 1000;
    if (v && a && !v.paused && Math.abs(a.currentTime - v.currentTime) > 0.3) a.currentTime = v.currentTime;
    if (leaving.current && offset >= leaving.current.until) {
      leaving.current.player.pause();
      leaving.current = null;
    }
    // A clip ends where the next starts: before its own end, when a transition overlaps them.
    if (offset >= at[act.index + 1] - at[act.index] - 0.02 || v?.ended) {
      if (act.index + 1 < d.items.length) {
        if (overlaps(d.items)[act.index] > 0) holdFrame(item, v);
        now.current = at[act.index + 1];
        cue(act.index + 1, 0, true);
      } else {
        now.current = at[at.length - 1];
        draw();
        return stop();
      }
    } else {
      now.current = at[act.index] + Math.max(0, offset);
    }
    const level = fadeLevel(d, now.current, at[at.length - 1]);
    if (a) a.volume = Math.min(1, item.volume) * level;
    else if (v) v.volume = Math.min(1, item.volume) * level;
    syncSounds(true);
    draw();
    if (performance.now() - shownAt.current > 80) {
      shownAt.current = performance.now();
      setT(now.current);
    }
    frame.current = requestAnimationFrame(loop);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cue, draw, mediaOf, stop, syncSounds]);

  const play = useCallback(() => {
    const d = docRef.current;
    if (d.items.length === 0) return;
    const end = totalOf(d.items);
    if (now.current >= end - 0.05) now.current = 0;
    const spot = clipAt(d.items, now.current);
    if (!spot) return;
    playingRef.current = true;
    setPlaying(true);
    cue(spot.index, spot.offset, true);
    cancelAnimationFrame(frame.current);
    frame.current = requestAnimationFrame(loop);
  }, [cue, loop]);

  const toggle = useCallback(() => (playingRef.current ? stop() : play()), [play, stop]);

  /** Moves the playhead. */
  const seek = useCallback(
    (to: number) => {
      const d = docRef.current;
      const end = totalOf(d.items);
      now.current = clamp(to, 0, end);
      setT(now.current);
      const spot = clipAt(d.items, now.current);
      if (spot) cue(spot.index, spot.offset, playingRef.current);
      syncSounds(playingRef.current);
      draw();
    },
    [cue, draw, syncSounds],
  );

  // A change to the edit shows at once; the playhead stays inside the video.
  useEffect(() => {
    if (now.current > total) now.current = total;
    if (!playingRef.current) {
      const spot = clipAt(doc.items, now.current);
      if (spot) cue(spot.index, spot.offset, false);
      setT(now.current);
    }
    draw();
  }, [doc, total, cue, draw]);

  useEffect(
    () => () => {
      cancelAnimationFrame(frame.current);
      // Leaving the page drops a recording under way.
      const rec = recording.current;
      recording.current = null;
      rec?.stream.getTracks().forEach((track) => track.stop());
      if (rec?.recorder.state === "recording") rec.recorder.stop();
    },
    [],
  );

  // ---------- recording a voice-over ----------
  const [voice, setVoice] = useState<Voice>(null);

  /** Keeps what was recorded, and lays it under the video from where recording began. */
  const keepVoice = useCallback(async () => {
    const rec = recording.current;
    if (!rec) return;
    recording.current = null;
    rec.stream.getTracks().forEach((track) => track.stop());
    const seconds = (performance.now() - rec.wall) / 1000;
    setVoice({ phase: "saving", from: rec.from });
    try {
      const bytes = new Uint8Array(await new Blob(rec.chunks, { type: rec.recorder.mimeType }).arrayBuffer());
      if (bytes.length === 0 || seconds < 0.3) throw text.sound.tooShort;
      const media = await api.saveVoice(bytes);
      const length = media.duration_ms != null ? media.duration_ms / 1000 : seconds;
      const id = newId();
      change((d) => {
        const total = totalOf(d.items);
        const item: SoundItem = {
          id,
          name: text.sound.voiceName(d.sounds.filter((x) => x.voice).length + 1),
          stream: media.stream,
          length,
          voice: true,
          path: media.path,
          start_ms: Math.round(rec.from * 1000),
          end_ms: Math.round(Math.min(rec.from + length, total) * 1000),
          from_ms: 0,
          volume: 1,
          fade_in_ms: 0,
          fade_out_ms: 0,
        };
        return { ...d, sounds: [...d.sounds, item] };
      });
      setSel({ kind: "sound", id });
      setTab("sound");
    } catch (why) {
      setError(text.sound.voiceFailed(String(why)));
    } finally {
      setVoice(null);
    }
  }, [change, text]);

  /** Records from the microphone while the video plays from the playhead, without its sound. */
  const startVoice = useCallback(async () => {
    if (recording.current || voice || docRef.current.items.length === 0) return;
    stop();
    setError(null);
    if (now.current >= totalOf(docRef.current.items) - 0.1) now.current = 0;
    setVoice({ phase: "asking", from: now.current });
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true } });
    } catch (why) {
      setVoice(null);
      setError(text.sound.noMicrophone(String(why)));
      return;
    }
    const type = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"].find((x) => MediaRecorder.isTypeSupported(x));
    const recorder = new MediaRecorder(stream, type ? { mimeType: type } : undefined);
    const chunks: Blob[] = [];
    recorder.ondataavailable = (e) => {
      if (e.data.size > 0) chunks.push(e.data);
    };
    recorder.onstop = () => void keepVoice();
    recording.current = { recorder, stream, chunks, from: now.current, wall: performance.now() };
    recorder.start(250);
    setVoice({ phase: "on", from: now.current });
    play();
  }, [keepVoice, play, stop, text, voice]);

  // ---------- editing the timeline ----------
  const selected = sel?.kind === "clip" ? doc.items.find((x) => x.id === sel.id) : undefined;

  const split = useCallback(() => {
    const d = docRef.current;
    const spot = clipAt(d.items, now.current);
    if (!spot) return;
    const item = d.items[spot.index];
    const cut = Math.round(sourceTime(item, spot.offset) * 1000);
    if (cut - item.start_ms < 100 || item.end_ms - cut < 100) return;
    const second = { ...item, id: newId(), start_ms: item.kind === "image" ? 0 : cut, end_ms: item.kind === "image" ? item.end_ms - cut : item.end_ms };
    // The first part goes straight into the second; the clip's transition stays at the end of the second.
    const first = { ...item, end_ms: cut, transition: null };
    change((x) => ({ ...x, items: [...x.items.slice(0, spot.index), first, second, ...x.items.slice(spot.index + 1)] }));
    setSel({ kind: "clip", id: second.id });
  }, [change]);

  const duplicate = useCallback(() => {
    if (!selected) return;
    const copy = { ...selected, id: newId() };
    change((x) => {
      const i = x.items.findIndex((y) => y.id === selected.id);
      return { ...x, items: [...x.items.slice(0, i + 1), copy, ...x.items.slice(i + 1)] };
    });
    setSel({ kind: "clip", id: copy.id });
  }, [change, selected]);

  const remove = useCallback(() => {
    if (!sel) return;
    change((x) => {
      switch (sel.kind) {
        case "clip":
          return { ...x, items: x.items.filter((y) => y.id !== sel.id) };
        // Deleting a joint takes its transition away: a straight cut again.
        case "joint":
          return { ...x, items: x.items.map((y) => (y.id === sel.id ? { ...y, transition: null } : y)) };
        case "text":
          return { ...x, texts: x.texts.filter((y) => y.id !== sel.id) };
        case "sound":
          return { ...x, sounds: x.sounds.filter((y) => y.id !== sel.id) };
        default:
          return { ...x, stickers: x.stickers.filter((y) => y.id !== sel.id) };
      }
    });
    setSel(null);
  }, [change, sel]);

  /** Trims the selected clip so it starts, or ends, at the playhead. */
  const trimTo = useCallback(
    (edge: "start" | "end") => {
      const d = docRef.current;
      const spot = clipAt(d.items, now.current);
      if (!spot || !selected || d.items[spot.index].id !== selected.id) return;
      const at = Math.round(sourceTime(selected, spot.offset) * 1000);
      change((x) => ({
        ...x,
        items: x.items.map((y) => {
          if (y.id !== selected.id) return y;
          if (y.kind === "image") return edge === "end" ? { ...y, end_ms: Math.max(100, at) } : { ...y, end_ms: Math.max(100, y.end_ms - at) };
          return edge === "start" ? { ...y, start_ms: Math.min(at, y.end_ms - 100) } : { ...y, end_ms: Math.max(at, y.start_ms + 100) };
        }),
      }));
    },
    [change, selected],
  );

  const addText = useCallback(() => {
    const from = Math.round(now.current * 1000);
    const item: TextItem = {
      id: newId(),
      text: text.text.sample,
      start_ms: from,
      end_ms: Math.max(from + 500, Math.min(from + 3000, Math.round(total * 1000))),
      x: 0.5,
      y: 0.5,
      size: 0.07,
      color: "#ffffff",
      background: null,
      font: "sans",
      bold: true,
      fade: false,
    };
    change((x) => ({ ...x, texts: [...x.texts, item] }));
    setSel({ kind: "text", id: item.id });
    setTab("text");
  }, [change, text, total]);

  const addSticker = useCallback(async () => {
    const path = await api.pickAnyFile(text.stickers.pickTitle).catch(() => null);
    if (!path) return;
    try {
      const media = await api.editMedia(path);
      if (media.kind !== "image") throw text.stickers.notPicture;
      const from = Math.round(now.current * 1000);
      const item: StickerItem = {
        id: newId(),
        name: media.name,
        stream: media.stream,
        path: media.path,
        start_ms: from,
        end_ms: Math.max(from + 500, Math.min(from + 3000, Math.round(total * 1000))),
        x: 0.5,
        y: 0.5,
        width: 0.3,
        opacity: 1,
      };
      change((x) => ({ ...x, stickers: [...x.stickers, item] }));
      setSel({ kind: "sticker", id: item.id });
      setTab("stickers");
    } catch (why) {
      setError(text.fileFailed(path.split(/[\\/]/).pop() ?? path, String(why)));
    }
  }, [change, text, total]);

  // Space plays and pauses; S splits; I and O trim to the playhead; Delete deletes; Ctrl+Z undoes.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const at = e.target as HTMLElement | null;
      if (at && (["INPUT", "TEXTAREA", "SELECT"].includes(at.tagName) || at.isContentEditable)) return;
      if (document.querySelector('[role="dialog"]')) return;
      const key = e.key.toLowerCase();
      if ((e.ctrlKey || e.metaKey) && key === "z") {
        if (e.shiftKey) redo();
        else undo();
      } else if ((e.ctrlKey || e.metaKey) && key === "y") redo();
      else if (e.ctrlKey || e.metaKey || e.altKey) return;
      else if (key === " ") {
        // On a button, Space presses that button.
        if (at?.tagName === "BUTTON") return;
        toggle();
      } else if (key === "s") split();
      else if (key === "i") trimTo("start");
      else if (key === "o") trimTo("end");
      else if (key === "delete" || key === "backspace") remove();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [toggle, split, trimTo, remove, undo, redo]);

  // ---------- dragging text and stickers on the video ----------
  const grab = useRef<{ dx: number; dy: number } | null>(null);
  function dragOverlay(kind: "text" | "sticker", item: TextItem | StickerItem) {
    return {
      onPointerDown: (e: ReactPointerEvent<HTMLElement>) => {
        if (e.button !== 0) return;
        e.stopPropagation();
        setSel({ kind, id: item.id });
        setTab(kind === "text" ? "text" : "stickers");
        const rect = frameRef.current?.getBoundingClientRect();
        if (!rect) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        grab.current = { dx: e.clientX - (rect.left + item.x * rect.width), dy: e.clientY - (rect.top + item.y * rect.height) };
      },
      onPointerMove: (e: ReactPointerEvent<HTMLElement>) => {
        const rect = frameRef.current?.getBoundingClientRect();
        if (!grab.current || !rect || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const x = clamp((e.clientX - grab.current.dx - rect.left) / rect.width, 0, 1);
        const y = clamp((e.clientY - grab.current.dy - rect.top) / rect.height, 0, 1);
        const list = kind === "text" ? "texts" : "stickers";
        change((d) => ({ ...d, [list]: (d[list] as (TextItem | StickerItem)[]).map((o) => (o.id === item.id ? { ...o, x, y } : o)) }), `move-${item.id}`);
      },
      onPointerUp: () => {
        grab.current = null;
      },
    };
  }

  const ms = t * 1000;
  const onScreen = (o: { start_ms: number; end_ms: number; id: string }) => (ms >= o.start_ms && ms < o.end_ms) || sel?.id === o.id;
  const videoTokens = useMemo(() => [...new Set(doc.items.filter((x) => x.kind !== "image" && x.video).map((x) => x.video!))], [doc.items]);
  const soundTokens = useMemo(() => [...new Set(doc.items.filter((x) => x.audio).map((x) => x.audio!))], [doc.items]);
  const warm = warmths(doc.items.map((x) => x.look));
  const current = clipAt(doc.items, t);
  const currentItem = current ? doc.items[current.index] : undefined;
  const cannotPlay = !!currentItem && currentItem.kind !== "image" && (!currentItem.video || broken.has(currentItem.video));
  const markBroken = (token: string) => setBroken((b) => new Set(b).add(token));

  const empty = doc.items.length === 0;

  /** Selects something, and opens the tab that changes it. */
  const choose = (next: Selection) => {
    setSel(next);
    if (!next) return;
    const tabs: Record<NonNullable<Selection>["kind"], Tab> = {
      clip: tab === "filters" || tab === "transition" ? tab : "clip",
      joint: "transition",
      text: "text",
      sticker: "stickers",
      sound: "sound",
    };
    setTab(tabs[next.kind]);
  };

  return (
    <div className="page page-editor">
      <div className="page-head">
        <h1>{text.title}</h1>
      </div>
      <div className="editor">
        <p className="page-intro">{text.intro}</p>
        <div className="editor-add">
          <form className="editor-open" onSubmit={submit}>
            <input
              type="text"
              value={link}
              onChange={(e) => setLink(e.target.value)}
              placeholder={text.link.placeholder}
              aria-label={text.link.label}
              spellCheck={false}
              autoFocus={empty && !props.start}
            />
            <button type="submit" className="btn btn-primary" disabled={!link.trim()}>
              {text.link.open}
            </button>
          </form>
          <button type="button" className="btn" title={text.addFilesTitle} onClick={() => void addFiles()}>
            <ImagePlus size={16} strokeWidth={2} aria-hidden="true" /> {text.addFiles}
          </button>
        </div>

        {error && (
          <p className="note note-error editor-error" role="alert">
            {error}
          </p>
        )}
        {opening > 0 && (
          <div className="editor-busy" role="status">
            <span>{text.opening}</span>
            <div className="bar bar-downloading bar-busy" />
          </div>
        )}

        {empty && opening === 0 && (
          <div className="empty editor-empty">
            <Scissors size={34} strokeWidth={1.6} aria-hidden="true" className="empty-icon" />
            <h2>{text.empty.title}</h2>
            <p>{text.empty.text}</p>
          </div>
        )}

        {!empty && (
          <>
            <div className="editor-work">
              <div className="editor-view">
                <div className="editor-stage" ref={stageRef} aria-label={text.player.region} role="region">
                  <div
                    className="editor-frame"
                    ref={frameRef}
                    style={{ width: box.w, height: box.h }}
                    onPointerDown={() => setSel(currentItem ? { kind: "clip", id: currentItem.id } : null)}
                  >
                    <canvas ref={canvasRef} onClick={toggle} />
                    {doc.stickers.filter(onScreen).map((s) => (
                      <img
                        key={s.id}
                        className={`editor-sticker${sel?.id === s.id ? " is-selected" : ""}${ms < s.start_ms || ms >= s.end_ms ? " is-off" : ""}`}
                        src={s.stream ? api.previewUrl(s.stream) : undefined}
                        alt=""
                        draggable={false}
                        style={{ left: `${s.x * 100}%`, top: `${s.y * 100}%`, width: `${s.width * 100}%`, opacity: s.opacity }}
                        {...dragOverlay("sticker", s)}
                      />
                    ))}
                    {doc.texts.filter(onScreen).map((x) => (
                      <TextOverlay key={x.id} item={x} at={t} height={box.h} selected={sel?.id === x.id} {...dragOverlay("text", x)} />
                    ))}
                    <div className="editor-fade" ref={fadeRef} aria-hidden="true" />
                    {voice?.phase === "on" && (
                      <span className="editor-recording" role="status">
                        {text.sound.recordingFor(stamp(Math.max(0, t - voice.from)))}
                      </span>
                    )}
                  </div>
                </div>
                {cannotPlay && <p className="editor-note">{text.player.noPreview}</p>}
              </div>
              <EditorInspector
                doc={doc}
                change={change}
                sel={sel}
                tab={tab}
                setTab={setTab}
                at={t}
                total={total}
                frame={[fw, fh]}
                quality={props.quality}
                go={props.go}
                addText={addText}
                addSticker={() => void addSticker()}
                addMusic={() => void addMusic()}
                voice={voice}
                startVoice={() => void startVoice()}
                stopVoice={stop}
                select={choose}
                trimTo={trimTo}
                remove={remove}
              />
            </div>

            <EditorTimeline
              doc={doc}
              change={change}
              t={t}
              total={total}
              playing={playing}
              sel={sel}
              select={choose}
              seek={seek}
              toggle={toggle}
              split={split}
              duplicate={duplicate}
              remove={remove}
              undo={history.past.length ? undo : null}
              redo={history.future.length ? redo : null}
            />
          </>
        )}

        {/* The players the preview draws from and plays the sound tracks with, and the colour steps CSS has no function for. */}
        <div className="editor-media" aria-hidden="true">
          {videoTokens.map((token) => (
            <video
              key={token}
              ref={(el) => {
                if (el) videos.current.set(token, el);
                else videos.current.delete(token);
              }}
              src={api.previewUrl(token)}
              preload="auto"
              playsInline
              muted
              onLoadedData={draw}
              onSeeked={draw}
              onError={() => markBroken(token)}
            />
          ))}
          {doc.sounds.map((x) =>
            x.stream ? (
              <audio
                key={x.id}
                ref={(el) => {
                  if (el) voices.current.set(x.id, el);
                  else voices.current.delete(x.id);
                }}
                src={api.previewUrl(x.stream)}
                preload="auto"
              />
            ) : null,
          )}
          {soundTokens.map((token) => (
            <audio
              key={token}
              ref={(el) => {
                if (el) sounds.current.set(token, el);
                else sounds.current.delete(token);
              }}
              src={api.previewUrl(token)}
              preload="auto"
              onError={() => markBroken(token)}
            />
          ))}
          <svg width="0" height="0">
            <defs>
              {warm.map((w) => (
                <filter key={w} id={warmthId(w)} colorInterpolationFilters="sRGB">
                  <feColorMatrix type="matrix" values={`${1 + w} 0 0 0 0  0 1 0 0 0  0 0 ${1 - w} 0 0  0 0 0 1 0`} />
                </filter>
              ))}
            </defs>
          </svg>
        </div>
      </div>
    </div>
  );
}

/** A picture to draw, and its size. */
interface Shown {
  image: CanvasImageSource;
  w: number;
  h: number;
}

/** Paints one clip over the whole of a canvas `W` by `H`: its picture
 *  turned, coloured and fitted as the render does, or, with nothing to show
 *  of it, its name on a plain card. */
function paintClip(ctx: CanvasRenderingContext2D, W: number, H: number, d: Doc, item: Item, shown: Shown | null) {
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.filter = "none";
  ctx.globalAlpha = 1;
  ctx.fillStyle = d.canvas.background;
  ctx.fillRect(0, 0, W, H);
  if (!shown) {
    ctx.fillStyle = "#1c1e24";
    ctx.fillRect(0, 0, W, H);
    ctx.fillStyle = "rgba(255,255,255,0.62)";
    ctx.font = `600 ${Math.round(H / 22)}px Inter, system-ui, sans-serif`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(item.title.length > 40 ? `${item.title.slice(0, 38)}…` : item.title, W / 2, H / 2, W * 0.9);
    return;
  }
  const { image, w: sw, h: sh } = shown;
  const turned = item.rotate % 180 === 90;
  const dw = turned ? sh : sw;
  const dh = turned ? sw : sh;
  const look = cssFilter(item.look);
  const paint = (scale: number, extra?: string) => {
    ctx.save();
    ctx.filter = extra ? (look === "none" ? extra : `${look} ${extra}`) : look;
    ctx.translate(W / 2, H / 2);
    // The render turns, then mirrors: the canvas applies the last step given first.
    ctx.scale(item.flip_h ? -1 : 1, item.flip_v ? -1 : 1);
    ctx.rotate((item.rotate * Math.PI) / 180);
    ctx.drawImage(image, (-sw * scale) / 2, (-sh * scale) / 2, sw * scale, sh * scale);
    ctx.restore();
  };
  const contain = Math.min(W / dw, H / dh);
  const cover = Math.max(W / dw, H / dh);
  const fit = d.canvas.fit;
  if (fit === "fill") paint(cover);
  else if (fit === "fit") paint(contain);
  else {
    const [rw, rh] = frameSize(d.canvas.aspect, d.export.size, firstSize(d));
    // FFmpeg's box blur at power 2 is about this soft; drawn a little larger so its edges stay full.
    const radius = blurRadius(rw, rh) * (W / rw) * 0.6;
    paint(cover * 1.06, `blur(${radius.toFixed(1)}px)`);
    paint(contain);
  }
}

/** Words over the preview, drawn as the render draws them: each line centred, with its own band. */
function TextOverlay(props: {
  item: TextItem;
  at: number;
  height: number;
  selected: boolean;
  onPointerDown: (e: ReactPointerEvent<HTMLElement>) => void;
  onPointerMove: (e: ReactPointerEvent<HTMLElement>) => void;
  onPointerUp: () => void;
}) {
  const { item, at, height } = props;
  const size = item.size * height;
  const s = item.start_ms / 1000;
  const e = item.end_ms / 1000;
  const shown = at >= s && at < e;
  let opacity = shown ? 1 : 0.45;
  if (shown && item.fade) {
    const f = fadeTime(e - s);
    opacity = at < s + f ? (at - s) / f : at > e - f ? (e - at) / f : 1;
  }
  const lines = item.text.replace(/\s+$/, "").split("\n");
  return (
    <div
      className={`editor-text${props.selected ? " is-selected" : ""}`}
      style={{
        left: `${item.x * 100}%`,
        top: `${item.y * 100}%`,
        fontSize: size,
        lineHeight: LINE_HEIGHT,
        fontFamily: FONTS[item.font],
        fontWeight: item.bold ? 700 : 400,
        color: item.color,
        opacity: clamp(opacity, 0, 1),
        textShadow: item.background ? "none" : `${Math.max(1, size / 24)}px ${Math.max(1, size / 24)}px 0 rgba(0,0,0,0.5)`,
      }}
      onPointerDown={props.onPointerDown}
      onPointerMove={props.onPointerMove}
      onPointerUp={props.onPointerUp}
    >
      {lines.map((line, i) => (
        <div key={i}>
          <span style={item.background ? { background: item.background, padding: "0.08em 0.22em" } : undefined}>{line || " "}</span>
        </div>
      ))}
    </div>
  );
}

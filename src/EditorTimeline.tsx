/* The Editor's timeline: the clips in the order they play, each as wide
 * as it lasts, with a button on each joint for the transition there, then
 * lanes of text, stickers and sound under them. A clip is dragged to move
 * it and trimmed by its two edges; the rest are dragged along their lane
 * and stretched by theirs. */
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { Blend, CopyPlus, Film, Image as Photo, Mic, Music, Pause, Play, Plus, Redo2, Scissors, Sticker, Trash2, Type, Undo2, VolumeX, ZoomIn, ZoomOut } from "lucide-react";
import type { Change, Selection } from "./Editor";
import { clamp, lengthOf, PHOTO_LONGEST, stamp, starts, type Doc, type SoundItem, type StickerItem, type TextItem } from "./editing";
import { t as tr } from "./i18n";

/** The steps between the ruler's marks, in seconds: the first that leaves room for its label. */
const MARKS = [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600];

/** Puts overlapping bars on lanes of their own, so none hides another. */
function lanes<T extends { id: string; start_ms: number; end_ms: number }>(items: T[]): Map<string, number> {
  const ends: number[] = [];
  const out = new Map<string, number>();
  for (const item of [...items].sort((a, b) => a.start_ms - b.start_ms)) {
    let lane = ends.findIndex((end) => end <= item.start_ms);
    if (lane < 0) lane = ends.length;
    ends[lane] = item.end_ms;
    out.set(item.id, lane);
  }
  return out;
}

export function EditorTimeline(props: {
  doc: Doc;
  change: Change;
  t: number;
  total: number;
  playing: boolean;
  sel: Selection;
  select: (sel: Selection) => void;
  seek: (to: number) => void;
  toggle: () => void;
  split: () => void;
  duplicate: () => void;
  remove: () => void;
  undo: (() => void) | null;
  redo: (() => void) | null;
}) {
  const { doc, change, t, total, sel } = props;
  const text = tr.editor.timeline;
  const scroll = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(600);
  const [zoom, setZoom] = useState(1);

  useLayoutEffect(() => {
    const box = scroll.current;
    if (!box) return;
    const watch = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    watch.observe(box);
    return () => watch.disconnect();
  }, []);

  /** Pixels for each second. */
  const pps = Math.max(1, ((width - 28) / Math.max(total, 1)) * zoom);
  const at = useMemo(() => starts(doc.items), [doc.items]);
  const step = MARKS.find((s) => s * pps >= 64) ?? 3600;
  const marks: number[] = [];
  for (let s = 0; s <= total + 1e-6 && marks.length < 400; s += step) marks.push(s);

  // While playing, the playhead stays in view.
  useEffect(() => {
    const box = scroll.current;
    if (!box || !props.playing) return;
    const x = t * pps;
    if (x > box.scrollLeft + box.clientWidth - 30 || x < box.scrollLeft) box.scrollLeft = Math.max(0, x - 40);
  }, [t, pps, props.playing]);

  const momentAt = (clientX: number) => {
    const rect = inner.current?.getBoundingClientRect();
    return rect ? clamp((clientX - rect.left) / pps, 0, total) : 0;
  };

  const seeking = {
    onPointerDown: (e: ReactPointerEvent<HTMLElement>) => {
      if (e.button !== 0) return;
      e.currentTarget.setPointerCapture(e.pointerId);
      props.seek(momentAt(e.clientX));
    },
    onPointerMove: (e: ReactPointerEvent<HTMLElement>) => {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) props.seek(momentAt(e.clientX));
    },
  };

  // ---------- moving a clip ----------
  const [moving, setMoving] = useState<{ id: string; index: number; x0: number; dx: number; moved: boolean } | null>(null);
  /** Where the clip being moved would land. */
  const target = useMemo(() => {
    if (!moving?.moved) return null;
    const middle = (at[moving.index] + lengthOf(doc.items[moving.index]) / 2) * pps + moving.dx;
    return doc.items.filter((item, i) => i !== moving.index && (at[i] + lengthOf(item) / 2) * pps < middle).length;
  }, [moving, at, doc.items, pps]);

  function moveClip(index: number, id: string) {
    return {
      onPointerDown: (e: ReactPointerEvent<HTMLElement>) => {
        if (e.button !== 0) return;
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        setMoving({ id, index, x0: e.clientX, dx: 0, moved: false });
      },
      onPointerMove: (e: ReactPointerEvent<HTMLElement>) => {
        if (!moving || moving.id !== id) return;
        const dx = e.clientX - moving.x0;
        setMoving({ ...moving, dx, moved: moving.moved || Math.abs(dx) > 4 });
      },
      onPointerUp: (e: ReactPointerEvent<HTMLElement>) => {
        if (!moving || moving.id !== id) return;
        if (moving.moved && target != null && target !== moving.index) {
          change((d) => {
            const items = d.items.filter((x) => x.id !== id);
            items.splice(target, 0, d.items[moving.index]);
            return { ...d, items };
          });
        } else if (!moving.moved) {
          props.seek(momentAt(e.clientX));
        }
        props.select({ kind: "clip", id });
        setMoving(null);
      },
      onPointerCancel: () => setMoving(null),
    };
  }

  // ---------- trimming a clip ----------
  const trim = useRef<{ x0: number; start: number; end: number } | null>(null);
  function trimEdge(index: number, edge: "start" | "end") {
    const item = doc.items[index];
    return {
      onPointerDown: (e: ReactPointerEvent<HTMLElement>) => {
        if (e.button !== 0) return;
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        trim.current = { x0: e.clientX, start: item.start_ms, end: item.end_ms };
      },
      onPointerMove: (e: ReactPointerEvent<HTMLElement>) => {
        const was = trim.current;
        if (!was || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const speed = item.kind === "image" ? 1 : item.speed;
        const delta = ((e.clientX - was.x0) / pps) * speed * 1000;
        const longest = (item.kind === "image" ? PHOTO_LONGEST : item.length) * 1000;
        let start = was.start;
        let end = was.end;
        if (edge === "start") start = Math.round(clamp(was.start + delta, 0, was.end - 100));
        else end = Math.round(clamp(was.end + delta, was.start + 100, Math.max(was.start + 100, longest)));
        change((d) => ({ ...d, items: d.items.map((x) => (x.id === item.id ? { ...x, start_ms: start, end_ms: end } : x)) }), `trim-${item.id}`);
        // The playhead shows the frame the edge is on.
        const length = (end - start) / 1000 / speed;
        requestAnimationFrame(() => props.seek(edge === "start" ? at[index] : at[index] + length - 0.04));
      },
      onPointerUp: () => {
        trim.current = null;
      },
    };
  }

  // ---------- moving text and stickers along their lanes ----------
  const shift = useRef<{ x0: number; start: number; end: number } | null>(null);
  function dragTime(kind: "text" | "sticker", item: TextItem | StickerItem, part: "move" | "start" | "end") {
    const list = kind === "text" ? "texts" : "stickers";
    return {
      onPointerDown: (e: ReactPointerEvent<HTMLElement>) => {
        if (e.button !== 0) return;
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        shift.current = { x0: e.clientX, start: item.start_ms, end: item.end_ms };
        props.select({ kind, id: item.id });
      },
      onPointerMove: (e: ReactPointerEvent<HTMLElement>) => {
        const was = shift.current;
        if (!was || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const delta = ((e.clientX - was.x0) / pps) * 1000;
        const span = was.end - was.start;
        const totalMs = total * 1000;
        let start = was.start;
        let end = was.end;
        if (part === "move") {
          start = Math.round(clamp(was.start + delta, 0, Math.max(0, totalMs - span)));
          end = start + span;
        } else if (part === "start") start = Math.round(clamp(was.start + delta, 0, was.end - 200));
        else end = Math.round(clamp(was.end + delta, was.start + 200, Math.max(was.start + 200, totalMs)));
        change((d) => ({ ...d, [list]: (d[list] as (TextItem | StickerItem)[]).map((x) => (x.id === item.id ? { ...x, start_ms: start, end_ms: end } : x)) }), `time-${item.id}`);
      },
      onPointerUp: () => {
        shift.current = null;
      },
    };
  }

  // ---------- moving sound along its lane ----------
  const slide = useRef<{ x0: number; start: number; end: number; from: number } | null>(null);
  /** A sound's start edge also moves where in its file it starts from, so what is heard stays put. */
  function dragSound(item: SoundItem, part: "move" | "start" | "end") {
    return {
      onPointerDown: (e: ReactPointerEvent<HTMLElement>) => {
        if (e.button !== 0) return;
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        slide.current = { x0: e.clientX, start: item.start_ms, end: item.end_ms, from: item.from_ms };
        props.select({ kind: "sound", id: item.id });
      },
      onPointerMove: (e: ReactPointerEvent<HTMLElement>) => {
        const was = slide.current;
        if (!was || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const delta = ((e.clientX - was.x0) / pps) * 1000;
        const totalMs = total * 1000;
        const fileMs = item.length > 0 ? item.length * 1000 : Infinity;
        let { start, end, from } = was;
        if (part === "move") {
          start = Math.round(clamp(was.start + delta, 0, Math.max(0, totalMs - 200)));
          end = start + (was.end - was.start);
        } else if (part === "start") {
          start = Math.round(clamp(was.start + delta, Math.max(0, was.start - was.from), was.end - 200));
          from = was.from + (start - was.start);
        } else end = Math.round(clamp(was.end + delta, was.start + 200, Math.max(was.start + 200, Math.min(totalMs, was.start + fileMs - was.from))));
        change((d) => ({ ...d, sounds: d.sounds.map((x) => (x.id === item.id ? { ...x, start_ms: start, end_ms: end, from_ms: from } : x)) }), `time-${item.id}`);
      },
      onPointerUp: () => {
        slide.current = null;
      },
    };
  }

  const textLanes = lanes(doc.texts);
  const stickerLanes = lanes(doc.stickers);
  const soundLanes = lanes(doc.sounds);
  const laneCount = (map: Map<string, number>) => Math.max(1, ...[...map.values()].map((n) => n + 1));
  const span = Math.max(total * pps + 28, width);

  const bar = (kind: "text" | "sticker", item: TextItem | StickerItem, lane: number, label: string) => (
    <div
      key={item.id}
      className={`tl-bar is-${kind}${sel?.id === item.id ? " is-selected" : ""}`}
      style={{ left: (item.start_ms / 1000) * pps, width: Math.max(8, ((item.end_ms - item.start_ms) / 1000) * pps), top: lane * 26 + 3 }}
      title={label}
      {...dragTime(kind, item, "move")}
    >
      <span className="tl-bar-edge is-start" {...dragTime(kind, item, "start")} />
      {kind === "text" ? <Type size={12} strokeWidth={2.2} aria-hidden="true" /> : <Sticker size={12} strokeWidth={2.2} aria-hidden="true" />}
      <span className="tl-bar-name">{label}</span>
      <span className="tl-bar-edge is-end" {...dragTime(kind, item, "end")} />
    </div>
  );

  return (
    <section className="timeline" aria-label={text.label}>
      <div className="timeline-tools">
        <button type="button" className="icon-btn is-outlined" aria-label={props.playing ? tr.editor.player.pause : tr.editor.player.play} title={props.playing ? tr.editor.player.pause : tr.editor.player.play} onClick={props.toggle}>
          {props.playing ? <Pause size={17} strokeWidth={2} aria-hidden="true" /> : <Play size={17} strokeWidth={2} aria-hidden="true" />}
        </button>
        <span className="editor-clock" dir="ltr">
          <strong>{stamp(t)}</strong> / {stamp(total)}
        </span>
        <span className="spacer" />
        <button type="button" className="btn btn-small" title={text.splitTitle} onClick={props.split}>
          <Scissors size={14} strokeWidth={2} aria-hidden="true" /> {text.split}
        </button>
        <button type="button" className="btn btn-small" title={text.duplicateTitle} disabled={sel?.kind !== "clip"} onClick={props.duplicate}>
          <CopyPlus size={14} strokeWidth={2} aria-hidden="true" /> {text.duplicate}
        </button>
        <button type="button" className="btn btn-small" title={text.removeTitle} disabled={!sel} onClick={props.remove}>
          <Trash2 size={14} strokeWidth={2} aria-hidden="true" /> {text.remove}
        </button>
        <span className="timeline-gap" />
        <button type="button" className="icon-btn" aria-label={text.undo} title={text.undo} disabled={!props.undo} onClick={() => props.undo?.()}>
          <Undo2 size={16} strokeWidth={2} aria-hidden="true" />
        </button>
        <button type="button" className="icon-btn" aria-label={text.redo} title={text.redo} disabled={!props.redo} onClick={() => props.redo?.()}>
          <Redo2 size={16} strokeWidth={2} aria-hidden="true" />
        </button>
        <button type="button" className="icon-btn" aria-label={text.zoomOut} title={text.zoomOut} disabled={zoom <= 1} onClick={() => setZoom((z) => Math.max(1, z / 1.6))}>
          <ZoomOut size={16} strokeWidth={2} aria-hidden="true" />
        </button>
        <button type="button" className="icon-btn" aria-label={text.zoomIn} title={text.zoomIn} disabled={zoom >= 60} onClick={() => setZoom((z) => Math.min(60, z * 1.6))}>
          <ZoomIn size={16} strokeWidth={2} aria-hidden="true" />
        </button>
      </div>

      {/* Time runs left to right in every language. */}
      <div className="timeline-scroll" ref={scroll} dir="ltr">
        <div className="timeline-inner" ref={inner} style={{ width: span }}>
          <div className="tl-ruler" {...seeking}>
            {marks.map((s) => (
              <span key={s} className="tl-mark" style={{ left: s * pps }}>
                {stamp(s).replace(/\.0$/, "")}
              </span>
            ))}
          </div>

          <div className="tl-track is-clips" aria-label={text.clips} {...seeking}>
            {doc.items.map((item, i) => {
              // As wide as it plays alone: up to where the next clip starts.
              const w = Math.max(6, (at[i + 1] - at[i]) * pps);
              const selected = sel?.kind === "clip" && sel.id === item.id;
              const dragging = moving?.id === item.id && moving.moved;
              return (
                <div
                  key={item.id}
                  className={`tl-clip is-${item.kind}${selected ? " is-selected" : ""}${dragging ? " is-dragging" : ""}`}
                  style={{
                    left: at[i] * pps,
                    width: w,
                    transform: dragging ? `translateX(${moving!.dx}px)` : undefined,
                    backgroundImage: item.thumb ? `url("${item.thumb}")` : undefined,
                  }}
                  title={text.clipTitle(item.title, stamp(lengthOf(item)))}
                  {...moveClip(i, item.id)}
                >
                  <span className="tl-clip-label">
                    {item.kind === "image" ? <Photo size={12} strokeWidth={2.2} aria-hidden="true" /> : <Film size={12} strokeWidth={2.2} aria-hidden="true" />}
                    {item.kind !== "image" && item.speed !== 1 && <b>{item.speed}×</b>}
                    {item.muted && <VolumeX size={12} strokeWidth={2.2} aria-hidden="true" />}
                    <span className="tl-clip-name">{item.title}</span>
                  </span>
                  {selected && !dragging && (
                    <>
                      {item.kind !== "image" && <span className="tl-handle is-start" title={text.trimStart} {...trimEdge(i, "start")} />}
                      <span className="tl-handle is-end" title={text.trimEnd} {...trimEdge(i, "end")} />
                    </>
                  )}
                </div>
              );
            })}
            {!moving?.moved &&
              doc.items.slice(0, -1).map((item, i) => {
                const name = item.transition ? (tr.editor.transition.names[item.transition.kind] ?? item.transition.kind) : null;
                const label = name ? text.jointSet(i + 1, i + 2, name) : text.joint(i + 1, i + 2);
                return (
                  <button
                    key={`joint-${item.id}`}
                    type="button"
                    className={`tl-joint${name ? " is-set" : ""}${sel?.kind === "joint" && sel.id === item.id ? " is-selected" : ""}`}
                    style={{ left: at[i + 1] * pps }}
                    title={label}
                    aria-label={label}
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={() => props.select({ kind: "joint", id: item.id })}
                  >
                    {name ? <Blend size={11} strokeWidth={2.4} aria-hidden="true" /> : <Plus size={11} strokeWidth={2.6} aria-hidden="true" />}
                  </button>
                );
              })}
            {target != null && moving && (
              <span
                className="tl-drop"
                // Where it lands: after the first `target` of the other clips.
                style={{ left: doc.items.filter((_, i) => i !== moving.index).slice(0, target).reduce((sum, x) => sum + lengthOf(x), 0) * pps }}
              />
            )}
          </div>

          <div className="tl-track is-overlays" aria-label={text.texts} style={{ height: laneCount(textLanes) * 26 + 6 }} {...seeking}>
            {doc.texts.map((x) => bar("text", x, textLanes.get(x.id) ?? 0, x.text.split("\n")[0] || "…"))}
          </div>
          <div className="tl-track is-overlays" aria-label={text.stickers} style={{ height: laneCount(stickerLanes) * 26 + 6 }} {...seeking}>
            {doc.stickers.map((x) => bar("sticker", x, stickerLanes.get(x.id) ?? 0, x.name))}
          </div>
          <div className="tl-track is-overlays" aria-label={text.sounds} style={{ height: laneCount(soundLanes) * 26 + 6 }} {...seeking}>
            {doc.sounds.map((x) => (
              <div
                key={x.id}
                className={`tl-bar is-sound${x.voice ? " is-voice" : ""}${sel?.id === x.id ? " is-selected" : ""}`}
                style={{ left: (x.start_ms / 1000) * pps, width: Math.max(8, ((x.end_ms - x.start_ms) / 1000) * pps), top: (soundLanes.get(x.id) ?? 0) * 26 + 3 }}
                title={text.soundTitle(x.name, stamp((x.end_ms - x.start_ms) / 1000))}
                {...dragSound(x, "move")}
              >
                <span className="tl-bar-edge is-start" {...dragSound(x, "start")} />
                {x.voice ? <Mic size={12} strokeWidth={2.2} aria-hidden="true" /> : <Music size={12} strokeWidth={2.2} aria-hidden="true" />}
                {x.volume === 0 && <VolumeX size={12} strokeWidth={2.2} aria-hidden="true" />}
                <span className="tl-bar-name">{x.name}</span>
                <span className="tl-bar-edge is-end" {...dragSound(x, "end")} />
              </div>
            ))}
          </div>

          <span className="tl-playhead" style={{ left: t * pps }} aria-hidden="true" />
        </div>
      </div>
    </section>
  );
}

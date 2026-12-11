/* The Editor's side panel, a tab for each kind of change: the selected
 * clip (trim, speed, sound, turn), its filter and adjustments, the
 * transition into the next clip and the video's fades, music and
 * voice-overs, text, stickers, the frame's shape, and the export. */
import { useEffect, useState, type ReactNode } from "react";
import { ArrowLeftRight, ArrowUpDown, Download, FolderOpen, Mic, Music, Play, Plus, RotateCw, Square, Trash2, VolumeX } from "lucide-react";
import { api, choiceOptions, type EditAspect, type EditLook, type EditText, type EditTransition } from "./api";
import type { Change, Selection, Voice } from "./Editor";
import {
  clamp,
  cssFilter,
  FILTERS,
  FONTS,
  lengthOf,
  overlaps,
  plainLook,
  readStamp,
  stamp,
  toProject,
  TRANSITIONS,
  type Doc,
  type Item,
  type SoundItem,
  type StickerItem,
  type TextItem,
} from "./editing";
import { t as tr } from "./i18n";
import { useApp } from "./ui";
import type { Nav } from "./views";

export type Tab = "clip" | "filters" | "transition" | "sound" | "text" | "stickers" | "format" | "export";
const TABS: Tab[] = ["clip", "filters", "transition", "sound", "text", "stickers", "format", "export"];
/** How long the whole video takes to fade in or out, in thousandths of a second. */
const FADES = [0, 500, 1000, 2000];

const SPEEDS = [0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4];
const SWATCHES = ["#ffffff", "#000000", "#ffd60a", "#ff453a", "#ff7ab6", "#0a84ff", "#30d158", "#bf5af2"];
const SIZES = [480, 720, 1080, 1440, 2160];
const RATES = [24, 25, 30, 60];
const SHAPES: EditAspect[] = ["source", "9:16", "1:1", "4:5", "16:9"];

// ---------- the export, kept while the page is away ----------

interface RenderState {
  /** How far along, 0 to 1, while exporting. */
  at: number | null;
  out: string | null;
  error: string | null;
}

let renderNow: RenderState = { at: null, out: null, error: null };
const renderWatchers = new Set<(state: RenderState) => void>();
function setRender(next: RenderState) {
  renderNow = next;
  renderWatchers.forEach((watch) => watch(next));
}
function useRender(): RenderState {
  const [state, set] = useState(renderNow);
  useEffect(() => {
    renderWatchers.add(set);
    return () => {
      renderWatchers.delete(set);
    };
  }, []);
  return state;
}

// ---------- small parts ----------

/** A moment typed as "1:02.5", read when the field is left or Enter is pressed. */
function StampField(props: { label: string; value: number; onChange: (seconds: number) => void }) {
  const [typed, setTyped] = useState<string | null>(null);
  const commit = () => {
    if (typed == null) return;
    const read = readStamp(typed);
    setTyped(null);
    if (read != null) props.onChange(read);
  };
  return (
    <label className="ep-time">
      <span>{props.label}</span>
      <input
        type="text"
        inputMode="decimal"
        dir="ltr"
        value={typed ?? stamp(props.value)}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
        }}
        spellCheck={false}
      />
    </label>
  );
}

/** A labelled slider with its value written beside it. */
function Slider(props: { label: string; value: number; min: number; max: number; step: number; show: (v: number) => string; onChange: (v: number) => void }) {
  return (
    <label className="ep-slider">
      <span className="ep-slider-head">
        <span>{props.label}</span>
        <span className="ep-slider-value" dir="ltr">
          {props.show(props.value)}
        </span>
      </span>
      <input type="range" min={props.min} max={props.max} step={props.step} value={props.value} onChange={(e) => props.onChange(Number(e.target.value))} />
    </label>
  );
}

function Chips<T extends string | number>(props: { label: string; value: T; options: { value: T; label: string }[]; onChange: (v: T) => void }) {
  return (
    <div className="video-choices ep-chips" role="radiogroup" aria-label={props.label}>
      {props.options.map((o) => (
        <button key={String(o.value)} type="button" role="radio" aria-checked={props.value === o.value} className={`video-choice${props.value === o.value ? " is-on" : ""}`} onClick={() => props.onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

function Swatches(props: { label: string; value: string | null; none?: string; onChange: (v: string | null) => void }) {
  return (
    <div className="ep-swatches" role="radiogroup" aria-label={props.label}>
      {props.none != null && (
        <button type="button" role="radio" aria-checked={props.value == null} className={`ep-swatch is-none${props.value == null ? " is-on" : ""}`} title={props.none} aria-label={props.none} onClick={() => props.onChange(null)} />
      )}
      {SWATCHES.map((c) => (
        <button key={c} type="button" role="radio" aria-checked={props.value === c} className={`ep-swatch${props.value === c ? " is-on" : ""}`} style={{ background: c }} title={c} aria-label={c} onClick={() => props.onChange(c)} />
      ))}
      <input type="color" className="ep-colour" value={props.value ?? "#ffffff"} aria-label={props.label} title={props.label} onChange={(e) => props.onChange(e.target.value)} />
    </div>
  );
}

function Field(props: { label: string; children: ReactNode; hint?: string }) {
  return (
    <div className="ep-field">
      <span className="ep-label">{props.label}</span>
      {props.children}
      {props.hint && <small className="ep-hint">{props.hint}</small>}
    </div>
  );
}

// ---------- the panel ----------

export function EditorInspector(props: {
  doc: Doc;
  change: Change;
  sel: Selection;
  tab: Tab;
  setTab: (tab: Tab) => void;
  /** The playhead. */
  at: number;
  total: number;
  /** The frame's size in pixels. */
  frame: [number, number];
  quality: string;
  go: (nav: Nav) => void;
  addText: () => void;
  addSticker: () => void;
  addMusic: () => void;
  voice: Voice;
  startVoice: () => void;
  stopVoice: () => void;
  select: (sel: Selection) => void;
  trimTo: (edge: "start" | "end") => void;
  remove: () => void;
}) {
  const text = tr.editor;
  const { doc, change, sel } = props;
  const item = sel?.kind === "clip" ? doc.items.find((x) => x.id === sel.id) : undefined;
  const words = sel?.kind === "text" ? doc.texts.find((x) => x.id === sel.id) : undefined;
  const sticker = sel?.kind === "sticker" ? doc.stickers.find((x) => x.id === sel.id) : undefined;

  const setItem = (patch: Partial<Item>, key?: string) =>
    item && change((d) => ({ ...d, items: d.items.map((x) => (x.id === item.id ? { ...x, ...patch } : x)) }), key && `${key}-${item.id}`);
  const setLook = (patch: Partial<EditLook>, key?: string) => item && setItem({ look: { ...item.look, ...patch } }, key);
  const setWords = (patch: Partial<TextItem>, key?: string) =>
    words && change((d) => ({ ...d, texts: d.texts.map((x) => (x.id === words.id ? { ...x, ...patch } : x)) }), key && `${key}-${words.id}`);
  const setSticker = (patch: Partial<StickerItem>, key?: string) =>
    sticker && change((d) => ({ ...d, stickers: d.stickers.map((x) => (x.id === sticker.id ? { ...x, ...patch } : x)) }), key && `${key}-${sticker.id}`);

  return (
    <aside className="editor-panel">
      <div className="ep-tabs" role="tablist">
        {TABS.map((tab) => (
          <button key={tab} type="button" role="tab" aria-selected={props.tab === tab} className={props.tab === tab ? "is-active" : ""} onClick={() => props.setTab(tab)}>
            {text.tabs[tab]}
          </button>
        ))}
      </div>
      <div className="ep-body" role="tabpanel">
        {props.tab === "clip" && (item ? <ClipPanel item={item} setItem={setItem} trimTo={props.trimTo} quality={props.quality} go={props.go} /> : <p className="ep-empty">{text.clip.none}</p>)}

        {props.tab === "filters" &&
          (item ? (
            <FilterPanel
              item={item}
              setLook={setLook}
              toAll={() => change((d) => ({ ...d, items: d.items.map((x) => ({ ...x, look: { ...item.look } })) }))}
            />
          ) : (
            <p className="ep-empty">{text.filters.none}</p>
          ))}

        {props.tab === "transition" && <TransitionPanel doc={doc} change={change} sel={sel} />}

        {props.tab === "sound" && (
          <SoundPanel
            doc={doc}
            change={change}
            sel={sel}
            select={props.select}
            at={props.at}
            total={props.total}
            addMusic={props.addMusic}
            voice={props.voice}
            startVoice={props.startVoice}
            stopVoice={props.stopVoice}
            remove={props.remove}
          />
        )}

        {props.tab === "text" && (
          <>
            <button type="button" className="btn ep-add" title={text.text.addTitle} onClick={props.addText}>
              <Plus size={15} strokeWidth={2.2} aria-hidden="true" /> {text.text.add}
            </button>
            {words ? <TextPanel words={words} setWords={setWords} total={props.total} at={props.at} remove={props.remove} /> : <p className="ep-empty">{text.text.none}</p>}
          </>
        )}

        {props.tab === "stickers" && (
          <>
            <button type="button" className="btn ep-add" title={text.stickers.addTitle} onClick={props.addSticker}>
              <Plus size={15} strokeWidth={2.2} aria-hidden="true" /> {text.stickers.add}
            </button>
            {sticker ? (
              <>
                <p className="ep-name" title={sticker.name}>
                  {sticker.name}
                </p>
                <Slider label={text.stickers.size} value={sticker.width} min={0.05} max={1} step={0.01} show={(v) => `${Math.round(v * 100)}%`} onChange={(v) => setSticker({ width: v }, "size")} />
                <Slider label={text.stickers.opacity} value={sticker.opacity} min={0.1} max={1} step={0.01} show={(v) => `${Math.round(v * 100)}%`} onChange={(v) => setSticker({ opacity: v }, "opacity")} />
                <Timing item={sticker} total={props.total} at={props.at} set={(p) => setSticker(p)} />
                <p className="ep-hint">{text.stickers.dragHint}</p>
                <button type="button" className="btn btn-small ep-remove" onClick={props.remove}>
                  <Trash2 size={14} strokeWidth={2} aria-hidden="true" /> {text.stickers.remove}
                </button>
              </>
            ) : (
              <p className="ep-empty">{text.stickers.none}</p>
            )}
          </>
        )}

        {props.tab === "format" && (
          <>
            <Field label={text.format.shape}>
              <div className="ep-shapes" role="radiogroup" aria-label={text.format.shape}>
                {SHAPES.map((shape) => (
                  <button
                    key={shape}
                    type="button"
                    role="radio"
                    aria-checked={doc.canvas.aspect === shape}
                    className={`ep-shape${doc.canvas.aspect === shape ? " is-on" : ""}`}
                    onClick={() => change((d) => ({ ...d, canvas: { ...d.canvas, aspect: shape } }))}
                  >
                    <span className={`ep-shape-mark is-${shape.replace(":", "x")}`} aria-hidden="true" />
                    {text.format.shapes[shape]}
                  </button>
                ))}
              </div>
            </Field>
            <Field label={text.format.fit} hint={text.format.fitHints[doc.canvas.fit]}>
              <div className="segmented" role="radiogroup" aria-label={text.format.fit}>
                {(["fit", "fill", "blur"] as const).map((fit) => (
                  <button key={fit} type="button" role="radio" aria-checked={doc.canvas.fit === fit} className={doc.canvas.fit === fit ? "is-active" : ""} onClick={() => change((d) => ({ ...d, canvas: { ...d.canvas, fit } }))}>
                    {text.format.fits[fit]}
                  </button>
                ))}
              </div>
            </Field>
            <Field label={text.format.background}>
              <Swatches label={text.format.background} value={doc.canvas.background} onChange={(c) => change((d) => ({ ...d, canvas: { ...d.canvas, background: c ?? "#000000" } }), "background")} />
            </Field>
          </>
        )}

        {props.tab === "export" && <ExportPanel doc={doc} change={change} frame={props.frame} total={props.total} />}
      </div>
    </aside>
  );
}

function ClipPanel(props: { item: Item; setItem: (patch: Partial<Item>, key?: string) => void; trimTo: (edge: "start" | "end") => void; quality: string; go: (nav: Nav) => void }) {
  const { item, setItem } = props;
  const text = tr.editor.clip;
  const { actions } = useApp();
  const photo = item.kind === "image";
  const [busy, setBusy] = useState(false);

  async function downloadPart() {
    setBusy(true);
    try {
      await api.add({
        url: item.source,
        via_site: true,
        media: { ...choiceOptions(props.quality === "transcript" ? "best" : props.quality), clip: { start_ms: Math.round(item.start_ms / 100) * 100, end_ms: Math.round(item.end_ms / 100) * 100, exact: true } },
      });
      actions.toast(text.partStarted);
      props.go("downloads");
    } catch (why) {
      actions.toast(String(why), "error");
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <p className="ep-name" title={item.title}>
        {item.title}
      </p>
      {photo ? (
        <div className="ep-row">
          <StampField label={text.duration} value={item.end_ms / 1000} onChange={(s) => setItem({ end_ms: Math.round(clamp(s, 0.1, 600) * 1000) })} />
        </div>
      ) : (
        <>
          <div className="ep-row">
            <StampField label={text.start} value={item.start_ms / 1000} onChange={(s) => setItem({ start_ms: Math.round(clamp(s, 0, item.end_ms / 1000 - 0.1) * 1000) })} />
            <StampField label={text.end} value={item.end_ms / 1000} onChange={(s) => setItem({ end_ms: Math.round(clamp(s, item.start_ms / 1000 + 0.1, item.length || s) * 1000) })} />
            <p className="ep-length">
              <span>{text.length}</span>
              <strong dir="ltr">{stamp(lengthOf(item))}</strong>
            </p>
          </div>
          <div className="ep-row">
            <button type="button" className="btn btn-small" title={text.setStartTitle} onClick={() => props.trimTo("start")}>
              {text.setStart}
            </button>
            <button type="button" className="btn btn-small" title={text.setEndTitle} onClick={() => props.trimTo("end")}>
              {text.setEnd}
            </button>
          </div>
          <Field label={text.speed}>
            <Chips label={text.speed} value={item.speed} options={SPEEDS.map((s) => ({ value: s, label: `${s}×` }))} onChange={(speed) => setItem({ speed })} />
          </Field>
          <Field label={text.volume}>
            {item.hasAudio ? (
              <div className="ep-row ep-volume">
                <button
                  type="button"
                  className={`icon-btn is-outlined${item.muted ? " is-active" : ""}`}
                  aria-pressed={item.muted}
                  aria-label={text.mute}
                  title={text.mute}
                  onClick={() => setItem({ muted: !item.muted })}
                >
                  <VolumeX size={16} strokeWidth={2} aria-hidden="true" />
                </button>
                <input type="range" min={0} max={2} step={0.05} value={item.volume} disabled={item.muted} aria-label={text.volume} onChange={(e) => setItem({ volume: Number(e.target.value) }, "volume")} />
                <span className="ep-slider-value" dir="ltr">
                  {Math.round(item.volume * 100)}%
                </span>
              </div>
            ) : (
              <small className="ep-hint">{text.noSound}</small>
            )}
          </Field>
        </>
      )}
      <Field label={text.turn}>
        <div className="ep-row">
          <button type="button" className="icon-btn is-outlined" aria-label={text.rotate} title={text.rotate} onClick={() => setItem({ rotate: ((item.rotate + 90) % 360) as Item["rotate"] })}>
            <RotateCw size={16} strokeWidth={2} aria-hidden="true" />
          </button>
          <button type="button" className={`icon-btn is-outlined${item.flip_h ? " is-active" : ""}`} aria-pressed={item.flip_h} aria-label={text.flipH} title={text.flipH} onClick={() => setItem({ flip_h: !item.flip_h })}>
            <ArrowLeftRight size={16} strokeWidth={2} aria-hidden="true" />
          </button>
          <button type="button" className={`icon-btn is-outlined${item.flip_v ? " is-active" : ""}`} aria-pressed={item.flip_v} aria-label={text.flipV} title={text.flipV} onClick={() => setItem({ flip_v: !item.flip_v })}>
            <ArrowUpDown size={16} strokeWidth={2} aria-hidden="true" />
          </button>
          {item.rotate !== 0 && <span className="ep-hint">{item.rotate}°</span>}
        </div>
      </Field>
      {item.kind === "link" && (
        <button type="button" className="btn btn-small ep-part" title={text.downloadPartTitle} disabled={busy} onClick={() => void downloadPart()}>
          <Download size={14} strokeWidth={2} aria-hidden="true" /> {text.downloadPart}
        </button>
      )}
    </>
  );
}

function FilterPanel(props: { item: Item; setLook: (patch: Partial<EditLook>, key?: string) => void; toAll: () => void }) {
  const { item, setLook } = props;
  const text = tr.editor.filters;
  const look = item.look;
  const percent = (v: number, at: number) => {
    const n = Math.round((v - at) * 100);
    return n > 0 ? `+${n}` : String(n);
  };
  return (
    <>
      <div className="ep-filters" role="radiogroup" aria-label={tr.editor.tabs.filters}>
        {["", ...Object.keys(FILTERS)].map((name) => (
          <button key={name || "none"} type="button" role="radio" aria-checked={look.filter === name} className={`ep-filter${look.filter === name ? " is-on" : ""}`} onClick={() => setLook({ filter: name })}>
            <span className="ep-filter-sample" style={{ backgroundImage: item.thumb ? `url("${item.thumb}")` : undefined, filter: cssFilter({ ...plainLook(), filter: name }) }} aria-hidden="true" />
            <span>{name ? (text.names[name] ?? name) : text.original}</span>
          </button>
        ))}
      </div>
      <h3 className="ep-heading">{text.adjust}</h3>
      <Slider label={text.brightness} value={look.brightness} min={0.5} max={1.5} step={0.01} show={(v) => percent(v, 1)} onChange={(v) => setLook({ brightness: v }, "brightness")} />
      <Slider label={text.contrast} value={look.contrast} min={0.5} max={1.5} step={0.01} show={(v) => percent(v, 1)} onChange={(v) => setLook({ contrast: v }, "contrast")} />
      <Slider label={text.saturation} value={look.saturation} min={0} max={2} step={0.01} show={(v) => percent(v, 1)} onChange={(v) => setLook({ saturation: v }, "saturation")} />
      <Slider label={text.warmth} value={look.warmth} min={-0.3} max={0.3} step={0.01} show={(v) => percent(v, 0)} onChange={(v) => setLook({ warmth: v }, "warmth")} />
      <div className="ep-row">
        <button type="button" className="btn btn-small" onClick={() => setLook({ ...plainLook(), filter: look.filter })}>
          {text.reset}
        </button>
        <button type="button" className="btn btn-small" title={text.toAllTitle} onClick={props.toAll}>
          {text.toAll}
        </button>
      </div>
    </>
  );
}

/** How a clip gives way to the next, and how the whole video starts and ends. */
function TransitionPanel(props: { doc: Doc; change: Change; sel: Selection }) {
  const { doc, change, sel } = props;
  const text = tr.editor.transition;
  // The joint after the selected clip, or the joint itself.
  const i = sel && (sel.kind === "joint" || sel.kind === "clip") ? doc.items.findIndex((x) => x.id === sel.id) : -1;
  const item = i >= 0 && i < doc.items.length - 1 ? doc.items[i] : undefined;
  const kind = item?.transition?.kind ?? "";
  const ms = item?.transition?.ms ?? 500;
  const actual = item ? overlaps(doc.items)[i] : 0;
  const setTransition = (next: EditTransition | null, key?: string) =>
    item && change((d) => ({ ...d, items: d.items.map((x) => (x.id === item.id ? { ...x, transition: next } : x)) }), key && `${key}-${item.id}`);
  const fades = FADES.map((v) => ({ value: v, label: v === 0 ? text.off : text.seconds(v / 1000) }));
  return (
    <>
      {item ? (
        <>
          <p className="ep-name">{text.between(i + 1, i + 2)}</p>
          <div className="ep-transitions" role="radiogroup" aria-label={tr.editor.tabs.transition}>
            {["", ...TRANSITIONS].map((k) => (
              <button
                key={k || "none"}
                type="button"
                role="radio"
                aria-checked={kind === k}
                className={`ep-transition${kind === k ? " is-on" : ""}`}
                title={k ? text.hints[k] : text.noneHint}
                onClick={() => setTransition(k ? { kind: k, ms } : null)}
              >
                <span className={`ep-transition-mark is-${k || "none"}`} aria-hidden="true" />
                <span>{k ? text.names[k] : text.none}</span>
              </button>
            ))}
          </div>
          {kind && (
            <>
              <Slider label={text.length} value={ms / 1000} min={0.2} max={2} step={0.1} show={(v) => text.seconds(v)} onChange={(v) => setTransition({ kind, ms: Math.round(v * 1000) }, "transition")} />
              {actual < ms / 1000 - 1e-3 && <p className="ep-hint">{text.shortened(text.seconds(actual))}</p>}
              <button
                type="button"
                className="btn btn-small"
                title={text.toAllTitle}
                onClick={() => change((d) => ({ ...d, items: d.items.map((x, j) => (j < d.items.length - 1 ? { ...x, transition: { kind, ms } } : x)) }))}
              >
                {text.toAll}
              </button>
            </>
          )}
        </>
      ) : (
        <p className="ep-empty">{doc.items.length < 2 ? text.needTwo : text.pick}</p>
      )}
      <h3 className="ep-heading">{text.ends}</h3>
      <Field label={text.fadeIn}>
        <Chips label={text.fadeIn} value={doc.fade_in_ms} options={fades} onChange={(v) => change((d) => ({ ...d, fade_in_ms: v }))} />
      </Field>
      <Field label={text.fadeOut} hint={text.fadeHint}>
        <Chips label={text.fadeOut} value={doc.fade_out_ms} options={fades} onChange={(v) => change((d) => ({ ...d, fade_out_ms: v }))} />
      </Field>
    </>
  );
}

/** Music and voice-overs under the video, and the clips' own sound. */
function SoundPanel(props: {
  doc: Doc;
  change: Change;
  sel: Selection;
  select: (sel: Selection) => void;
  at: number;
  total: number;
  addMusic: () => void;
  voice: Voice;
  startVoice: () => void;
  stopVoice: () => void;
  remove: () => void;
}) {
  const { doc, change, sel, voice } = props;
  const text = tr.editor.sound;
  const sound = sel?.kind === "sound" ? doc.sounds.find((x) => x.id === sel.id) : undefined;
  const setSound = (patch: Partial<SoundItem>, key?: string) =>
    sound && change((d) => ({ ...d, sounds: d.sounds.map((x) => (x.id === sound.id ? { ...x, ...patch } : x)) }), key && `${key}-${sound.id}`);
  const withSound = doc.items.filter((x) => x.hasAudio);
  const allMuted = withSound.length > 0 && withSound.every((x) => x.muted);
  return (
    <>
      <div className="ep-row ep-sound-add">
        <button type="button" className="btn" title={text.addMusicTitle} disabled={!!voice} onClick={props.addMusic}>
          <Music size={15} strokeWidth={2.2} aria-hidden="true" /> {text.addMusic}
        </button>
        {voice?.phase === "on" ? (
          <button type="button" className="btn ep-recording" title={text.stopTitle} onClick={props.stopVoice}>
            <Square size={12} strokeWidth={2.6} aria-hidden="true" /> {text.stop(stamp(Math.max(0, props.at - voice.from)))}
          </button>
        ) : (
          <button type="button" className="btn" title={text.recordTitle} disabled={!!voice} onClick={props.startVoice}>
            <Mic size={15} strokeWidth={2.2} aria-hidden="true" /> {voice?.phase === "asking" ? text.asking : voice?.phase === "saving" ? text.saving : text.record}
          </button>
        )}
      </div>
      <p className="ep-hint">{text.recordHint}</p>
      {doc.sounds.length > 0 && (
        <ul className="ep-sounds" aria-label={text.tracks}>
          {doc.sounds.map((x) => (
            <li key={x.id}>
              <button type="button" className={`ep-sound${sel?.id === x.id ? " is-on" : ""}`} aria-pressed={sel?.id === x.id} onClick={() => props.select({ kind: "sound", id: x.id })}>
                {x.voice ? <Mic size={14} strokeWidth={2.2} aria-hidden="true" /> : <Music size={14} strokeWidth={2.2} aria-hidden="true" />}
                <span className="ep-sound-name" title={x.name}>
                  {x.name}
                </span>
                <span className="ep-sound-time" dir="ltr">
                  {stamp(x.start_ms / 1000)} – {stamp(x.end_ms / 1000)}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {sound ? (
        <>
          <Field label={text.volume}>
            <div className="ep-row ep-volume">
              <input type="range" min={0} max={2} step={0.05} value={sound.volume} aria-label={text.volume} onChange={(e) => setSound({ volume: Number(e.target.value) }, "volume")} />
              <span className="ep-slider-value" dir="ltr">
                {Math.round(sound.volume * 100)}%
              </span>
            </div>
          </Field>
          <Slider label={text.fadeIn} value={sound.fade_in_ms / 1000} min={0} max={5} step={0.1} show={(v) => (v ? tr.editor.transition.seconds(v) : tr.editor.transition.off)} onChange={(v) => setSound({ fade_in_ms: Math.round(v * 1000) }, "fade-in")} />
          <Slider label={text.fadeOut} value={sound.fade_out_ms / 1000} min={0} max={5} step={0.1} show={(v) => (v ? tr.editor.transition.seconds(v) : tr.editor.transition.off)} onChange={(v) => setSound({ fade_out_ms: Math.round(v * 1000) }, "fade-out")} />
          <Timing label={text.plays} item={sound} total={props.total} at={props.at} set={(p) => setSound(p)} />
          {sound.length > 0 && (
            <div className="ep-row">
              <StampField
                label={text.from}
                value={sound.from_ms / 1000}
                onChange={(s) => setSound({ from_ms: Math.round(clamp(s, 0, Math.max(0, sound.length - (sound.end_ms - sound.start_ms) / 1000)) * 1000) })}
              />
              <p className="ep-length">
                <span>{text.fileLength}</span>
                <strong dir="ltr">{stamp(sound.length)}</strong>
              </p>
            </div>
          )}
          <button type="button" className="btn btn-small ep-remove" onClick={props.remove}>
            <Trash2 size={14} strokeWidth={2} aria-hidden="true" /> {text.remove}
          </button>
        </>
      ) : (
        doc.sounds.length === 0 && <p className="ep-empty">{text.none}</p>
      )}
      <h3 className="ep-heading">{text.clipsSound}</h3>
      <button
        type="button"
        className="btn btn-small"
        title={allMuted ? text.unmuteClipsTitle : text.muteClipsTitle}
        disabled={withSound.length === 0}
        onClick={() => change((d) => ({ ...d, items: d.items.map((x) => (x.hasAudio ? { ...x, muted: !allMuted } : x)) }))}
      >
        <VolumeX size={14} strokeWidth={2} aria-hidden="true" /> {allMuted ? text.unmuteClips : text.muteClips}
      </button>
    </>
  );
}

/** When an overlay is on screen (or a sound plays), as two moments of the finished video. */
function Timing(props: { label?: string; item: { start_ms: number; end_ms: number }; total: number; at: number; set: (patch: { start_ms?: number; end_ms?: number }) => void }) {
  const text = tr.editor.text;
  const { item } = props;
  return (
    <Field label={props.label ?? text.timing}>
      <div className="ep-row">
        <StampField label={text.from} value={item.start_ms / 1000} onChange={(s) => props.set({ start_ms: Math.round(clamp(s, 0, item.end_ms / 1000 - 0.2) * 1000) })} />
        <StampField label={text.to} value={item.end_ms / 1000} onChange={(s) => props.set({ end_ms: Math.round(clamp(s, item.start_ms / 1000 + 0.2, Math.max(props.total, item.start_ms / 1000 + 0.2)) * 1000) })} />
      </div>
    </Field>
  );
}

function TextPanel(props: { words: TextItem; setWords: (patch: Partial<TextItem>, key?: string) => void; total: number; at: number; remove: () => void }) {
  const { words, setWords } = props;
  const text = tr.editor.text;
  return (
    <>
      <label className="ep-field">
        <span className="ep-label">{text.words}</span>
        <textarea className="ep-words" rows={3} value={words.text} onChange={(e) => setWords({ text: e.target.value }, "words")} style={{ fontFamily: FONTS[words.font] }} />
      </label>
      <Field label={text.font}>
        <div className="ep-row">
          <Chips label={text.font} value={words.font} options={(Object.keys(text.fonts) as EditText["font"][]).map((f) => ({ value: f, label: text.fonts[f] }))} onChange={(font) => setWords({ font })} />
          <button type="button" className={`icon-btn is-outlined ep-bold${words.bold ? " is-active" : ""}`} aria-pressed={words.bold} aria-label={text.bold} title={text.bold} onClick={() => setWords({ bold: !words.bold })}>
            B
          </button>
        </div>
      </Field>
      <Slider label={text.size} value={words.size} min={0.02} max={0.2} step={0.005} show={(v) => `${Math.round(v * 1000) / 10}%`} onChange={(v) => setWords({ size: v }, "size")} />
      <Field label={text.colour}>
        <Swatches label={text.colour} value={words.color} onChange={(c) => setWords({ color: c ?? "#ffffff" }, "colour")} />
      </Field>
      <Field label={text.band}>
        <Swatches label={text.band} value={words.background} none={text.noBand} onChange={(c) => setWords({ background: c }, "band")} />
      </Field>
      <label className="toggle ep-toggle">
        <input type="checkbox" checked={words.fade} onChange={(e) => setWords({ fade: e.target.checked })} />
        <span className="toggle-dot" aria-hidden="true" />
        <span>{text.fade}</span>
      </label>
      <Timing item={words} total={props.total} at={props.at} set={(p) => setWords(p)} />
      <p className="ep-hint">{text.dragHint}</p>
      <button type="button" className="btn btn-small ep-remove" onClick={props.remove}>
        <Trash2 size={14} strokeWidth={2} aria-hidden="true" /> {text.remove}
      </button>
    </>
  );
}

function ExportPanel(props: { doc: Doc; change: Change; frame: [number, number]; total: number }) {
  const { doc, change } = props;
  const text = tr.editor.output;
  const { actions } = useApp();
  const state = useRender();
  const sound = doc.export.format === "mp3";
  const working = state.at != null;

  async function go() {
    setRender({ at: 0, out: null, error: null });
    const unlisten = await api.onEditProgress((at) => {
      if (renderNow.at != null) setRender({ ...renderNow, at });
    });
    try {
      const out = await api.renderEdit(toProject(doc, tr.editor.untitled));
      setRender({ at: null, out, error: null });
      actions.toast(text.done);
    } catch (why) {
      const stopped = String(why) === "Export stopped";
      setRender({ at: null, out: null, error: stopped ? null : text.failed(String(why)) });
      if (stopped) actions.toast(text.stopped);
    } finally {
      unlisten();
    }
  }

  const setExport = (patch: Partial<Doc["export"]>) => change((d) => ({ ...d, export: { ...d.export, ...patch } }));
  return (
    <>
      <label className="ep-field">
        <span className="ep-label">{text.name}</span>
        <input type="text" value={doc.name} placeholder={tr.editor.untitled} onChange={(e) => change((d) => ({ ...d, name: e.target.value }), "name")} spellCheck={false} />
      </label>
      <Field label={text.format}>
        <div className="segmented" role="radiogroup" aria-label={text.format}>
          {(["mp4", "mp3"] as const).map((format) => (
            <button key={format} type="button" role="radio" aria-checked={doc.export.format === format} className={doc.export.format === format ? "is-active" : ""} onClick={() => setExport({ format })}>
              {text[format]}
            </button>
          ))}
        </div>
      </Field>
      {!sound && (
        <>
          <Field label={text.size}>
            <Chips label={text.size} value={doc.export.size} options={SIZES.map((s) => ({ value: s, label: text.sizeOption(s) }))} onChange={(size) => setExport({ size })} />
          </Field>
          <Field label={text.frameRate}>
            <Chips label={text.frameRate} value={doc.export.fps} options={RATES.map((r) => ({ value: r, label: text.fps(r) }))} onChange={(fps) => setExport({ fps })} />
          </Field>
        </>
      )}
      <p className="ep-summary" dir="ltr">
        {sound ? text.summarySound(stamp(props.total)) : text.summary(props.frame[0], props.frame[1], stamp(props.total))}
      </p>
      {working ? (
        <div className="ep-progress" role="status">
          <span>{text.working(Math.round((state.at ?? 0) * 100))}</span>
          <div className="bar bar-downloading">
            <div className="fill" style={{ width: `${(state.at ?? 0) * 100}%` }} />
          </div>
          <button type="button" className="btn btn-small" onClick={() => void api.cancelRender()}>
            <Square size={12} strokeWidth={2.4} aria-hidden="true" /> {text.stop}
          </button>
        </div>
      ) : (
        <button type="button" className="btn btn-primary ep-go" title={text.goTitle} disabled={doc.items.length === 0} onClick={() => void go()}>
          <Download size={16} strokeWidth={2.2} aria-hidden="true" /> {text.go}
        </button>
      )}
      {state.out && !working && (
        <div className="ep-done">
          <span className="ep-done-name" title={state.out}>
            {text.done}: {state.out.split(/[\\/]/).pop()}
          </span>
          <button type="button" className="btn btn-small" onClick={() => void api.openRender(state.out!).catch((why) => actions.toast(String(why), "error"))}>
            <Play size={13} strokeWidth={2.2} aria-hidden="true" /> {text.open}
          </button>
          <button type="button" className="btn btn-small" onClick={() => void api.revealRender(state.out!).catch((why) => actions.toast(String(why), "error"))}>
            <FolderOpen size={13} strokeWidth={2.2} aria-hidden="true" /> {text.show}
          </button>
        </div>
      )}
      {state.error && (
        <p className="note note-error" role="alert">
          {state.error}
        </p>
      )}
      <p className="ep-hint">{text.note}</p>
    </>
  );
}

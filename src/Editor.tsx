/* The Editor page: a part of a video is chosen while the video plays, and
 * only that part is downloaded.
 *
 * Nothing is downloaded to play it: the player reads a small stream of the
 * video through the app, a piece at a time (the engine's clip.rs). The
 * download itself fetches just the part between the two moments. */
import { useCallback, useEffect, useRef, useState, type FormEvent, type KeyboardEvent, type PointerEvent } from "react";
import { Download, Pause, Play, Repeat, Scissors, Volume2, VolumeX } from "lucide-react";
import { api, choiceOptions, formatDuration, looksLikeUrl, type ClipSource, type MediaInfo } from "./api";
import { t } from "./i18n";
import { useApp } from "./ui";
import type { Nav } from "./views";

/** A video sent here from another page: its link, and what is already known of it. */
export interface EditorStart {
  url: string;
  info?: MediaInfo;
}

/** The shortest clip, in seconds. */
const SHORTEST = 0.5;

/** What the editor has open, kept while another page shows, so coming back
 *  finds the video and the chosen part as they were left. */
let kept: { url: string; source: ClipSource; start: number; end: number; choice: string; exact: boolean } | null = null;

/** "1:02:03.5" or "2:03.5": a moment, to a tenth of a second. */
function stamp(seconds: number): string {
  const tenths = Math.max(0, Math.round(seconds * 10));
  const whole = Math.floor(tenths / 10);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = `${String(whole % 60).padStart(2, "0")}.${tenths % 10}`;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** Reads a typed moment: "1:02:03.5", "2:03" or plain seconds. */
function readStamp(text: string): number | null {
  const parts = text.trim().replace(/,/g, ".").split(":");
  if (parts.length === 0 || parts.length > 3 || parts.some((p) => !/^\d+(\.\d*)?$/.test(p.trim()))) return null;
  return parts.reduce((total, part) => total * 60 + Number(part), 0);
}

const clamp = (value: number, low: number, high: number) => Math.min(Math.max(value, low), high);

export function EditorView(props: {
  /** The usual quality, to start from. */
  quality: string;
  go: (nav: Nav) => void;
  start: EditorStart | null;
  onStarted: () => void;
}) {
  const { actions } = useApp();
  const text = t.editor;
  /** What is typed in the link box. */
  const [link, setLink] = useState(kept?.url ?? "");
  /** The link of the video that is open, or being opened. */
  const [url, setUrl] = useState(kept?.url ?? "");
  const [source, setSource] = useState<ClipSource | null>(kept?.source ?? null);
  /** What Home already knew of the video: shown while it is opened. */
  const [known, setKnown] = useState<MediaInfo | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The part chosen, in seconds from the video's start. */
  const [start, setStart] = useState(kept?.start ?? 0);
  const [end, setEnd] = useState(kept?.end ?? 0);
  /** The video's length: what the site says, then what the player finds. */
  const [length, setLength] = useState(kept?.source.info.duration ?? 0);
  /** Where the player is. */
  const [time, setTime] = useState(kept?.start ?? 0);
  const [playing, setPlaying] = useState(false);
  const [muted, setMuted] = useState(false);
  /** The player could not play the stream it was given. */
  const [unplayable, setUnplayable] = useState(false);
  /** "best", "audio" or a height such as "720". */
  const [choice, setChoice] = useState(kept?.choice ?? "best");
  const [exact, setExact] = useState(kept?.exact ?? true);
  const [busy, setBusy] = useState(false);
  /** The two time fields as typed, until they are read. */
  const [typed, setTyped] = useState<{ start?: string; end?: string }>({});

  const video = useRef<HTMLVideoElement>(null);
  const sound = useRef<HTMLAudioElement>(null);
  const track = useRef<HTMLDivElement>(null);
  /** Playing stops at the clip's end while only the clip is being played. */
  const stopAt = useRef<number | null>(null);
  const asked = useRef(0);

  const info = source?.info ?? known;
  const canPlay = !!source?.video && !unplayable;

  const open = useCallback(
    (address: string, already?: MediaInfo) => {
      const target = address.trim();
      if (!target) return;
      const mine = ++asked.current;
      setUrl(target);
      setSource(null);
      setKnown(already ?? null);
      setError(null);
      setLoading(true);
      setUnplayable(false);
      setPlaying(false);
      setTime(0);
      setTyped({});
      api
        .clipSource(target)
        .then((found) => {
          if (mine !== asked.current) return;
          const total = found.info.duration ?? 0;
          setSource(found);
          setLength(total);
          setStart(0);
          // Half a minute to begin with, or the whole of a shorter video.
          setEnd(Math.min(total, 30));
          // The usual quality, or the nearest one below it that this video has.
          const usual = Number(props.quality);
          const fits = Number.isFinite(usual) ? found.info.heights.find((h) => h <= usual) : undefined;
          setChoice(props.quality === "audio" ? "audio" : fits ? String(fits) : "best");
        })
        .catch((why) => mine === asked.current && setError(text.failed(String(why))))
        .finally(() => mine === asked.current && setLoading(false));
    },
    [props.quality],
  );

  // A video sent from Home opens straight away.
  useEffect(() => {
    if (!props.start) return;
    setLink(props.start.url);
    open(props.start.url, props.start.info);
    props.onStarted();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.start]);

  // What is open is remembered for the way back.
  useEffect(() => {
    if (source) kept = { url, source, start, end, choice, exact };
  }, [url, source, start, end, choice, exact]);

  /** Moves the player, and its sound with it. */
  const seek = useCallback((to: number) => {
    setTime(to);
    if (video.current) video.current.currentTime = to;
    if (sound.current) sound.current.currentTime = to;
  }, []);

  function toggle() {
    const player = video.current;
    if (!player || !canPlay) return;
    stopAt.current = null;
    if (player.paused) void player.play().catch(() => {});
    else player.pause();
  }

  /** Plays the chosen part from its start, and stops at its end. */
  function playClip() {
    const player = video.current;
    if (!player || !canPlay) return;
    seek(start);
    stopAt.current = end;
    void player.play().catch(() => {});
  }

  // The player's sound may be a stream of its own: it follows the picture.
  useEffect(() => {
    const player = video.current;
    if (!player) return;
    const own = () => sound.current;
    const together = () => {
      const s = own();
      if (s && Math.abs(s.currentTime - player.currentTime) > 0.3) s.currentTime = player.currentTime;
    };
    const onPlay = () => {
      setPlaying(true);
      together();
      void own()?.play().catch(() => {});
    };
    const onPause = () => {
      setPlaying(false);
      own()?.pause();
    };
    const onWaiting = () => own()?.pause();
    const onPlaying = () => {
      together();
      if (!player.paused) void own()?.play().catch(() => {});
    };
    const onTime = () => {
      const now = player.currentTime;
      if (stopAt.current != null && now >= stopAt.current) {
        stopAt.current = null;
        player.pause();
      }
      setTime(now);
      if (!player.paused) together();
    };
    const onLength = () => {
      // The player knows the length to the fraction; the site gave whole seconds.
      if (Number.isFinite(player.duration) && player.duration > 0) {
        setLength(player.duration);
        setEnd((now) => Math.min(now, player.duration));
      }
    };
    const onError = () => setUnplayable(true);
    const listeners: [string, () => void][] = [
      ["play", onPlay],
      ["pause", onPause],
      ["ended", onPause],
      ["waiting", onWaiting],
      ["playing", onPlaying],
      ["seeked", together],
      ["timeupdate", onTime],
      ["loadedmetadata", onLength],
      ["error", onError],
    ];
    listeners.forEach(([name, run]) => player.addEventListener(name, run));
    return () => listeners.forEach(([name, run]) => player.removeEventListener(name, run));
  }, [source]);

  /** Sets one end of the part, keeping it a part: the start before the end.
   *  A handle stops at the other one. A moment that is named ("start
   *  here", a typed time) is taken as said: if it lies past the other end,
   *  that end moves along, and the part keeps its length. `show`: the
   *  player goes to the moment. */
  const setEdge = useCallback(
    (edge: "start" | "end", to: number, how: { show?: boolean; push?: boolean } = {}) => {
      const show = how.show ?? true;
      const span = end - start;
      if (edge === "start") {
        let at = clamp(to, 0, Math.max(0, end - SHORTEST));
        if (how.push && to > end - SHORTEST) {
          at = clamp(to, 0, Math.max(0, length - SHORTEST));
          setEnd(Math.min(length, at + span));
        }
        setStart(at);
        if (show) seek(at);
      } else {
        let at = clamp(to, Math.min(length, start + SHORTEST), length);
        if (how.push && to < start + SHORTEST) {
          at = clamp(to, Math.min(length, SHORTEST), length);
          setStart(Math.max(0, at - span));
        }
        setEnd(at);
        if (show) seek(at);
      }
      setTyped({});
    },
    [start, end, length, seek],
  );

  /** The moment under the pointer on the timeline. */
  function momentAt(e: PointerEvent): number {
    const box = track.current?.getBoundingClientRect();
    if (!box || box.width === 0) return 0;
    return clamp((e.clientX - box.left) / box.width, 0, 1) * length;
  }

  /** Dragging: an end of the part, or the player's place. */
  function drag(what: "start" | "end" | "time") {
    return {
      onPointerDown: (e: PointerEvent<HTMLElement>) => {
        if (e.button !== 0) return;
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        stopAt.current = null;
        if (what === "time") seek(momentAt(e));
      },
      onPointerMove: (e: PointerEvent<HTMLElement>) => {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        if (what === "time") seek(momentAt(e));
        else setEdge(what, momentAt(e));
      },
    };
  }

  function edgeKeys(edge: "start" | "end") {
    return (e: KeyboardEvent) => {
      const step = e.altKey ? 0.1 : e.shiftKey ? 10 : 1;
      const now = edge === "start" ? start : end;
      const to =
        e.key === "ArrowLeft" || e.key === "ArrowDown"
          ? now - step
          : e.key === "ArrowRight" || e.key === "ArrowUp"
            ? now + step
            : e.key === "Home"
              ? 0
              : e.key === "End"
                ? length
                : null;
      if (to == null) return;
      e.preventDefault();
      setEdge(edge, to);
    };
  }

  // Space plays and pauses; I and O set the part's start and end where the player is.
  useEffect(() => {
    if (!source) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      const at = e.target as HTMLElement | null;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (at && (["INPUT", "TEXTAREA", "SELECT"].includes(at.tagName) || at.isContentEditable)) return;
      if (document.querySelector('[role="dialog"]')) return;
      const key = e.key.toLowerCase();
      // On a button, Space presses that button.
      if (key === " " && at?.tagName === "BUTTON") return;
      if (key === " ") toggle();
      else if (key === "i") setEdge("start", time, { show: false, push: true });
      else if (key === "o") setEdge("end", time, { show: false, push: true });
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [source, time, setEdge, canPlay]);

  function commit(edge: "start" | "end") {
    const written = typed[edge];
    if (written == null) return;
    const read = readStamp(written);
    if (read == null) setTyped((now) => ({ ...now, [edge]: undefined }));
    else setEdge(edge, read, { push: true });
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!looksLikeUrl(link) || !link.trim().toLowerCase().startsWith("http")) {
      setError(text.link.notALink);
      return;
    }
    open(link);
  }

  async function download() {
    if (!source || busy) return;
    setBusy(true);
    try {
      await api.add({
        url,
        via_site: true,
        media: {
          ...choiceOptions(choice),
          // To the tenth of a second, as the page shows the two moments.
          clip: { start_ms: Math.round(start * 10) * 100, end_ms: Math.round(end * 10) * 100, exact },
        },
      });
      actions.toast(text.started);
      props.go("downloads");
    } catch (why) {
      actions.toast(String(why), "error");
    } finally {
      setBusy(false);
    }
  }

  const share = (seconds: number) => `${length > 0 ? clamp((seconds / length) * 100, 0, 100) : 0}%`;
  const choices = source
    ? [
        { value: "best", label: t.views.quality.best },
        ...source.info.heights.map((h) => ({
          value: String(h),
          label: h === 2160 ? t.views.quality.fourK(h) : t.common.quality.height(String(h)),
        })),
        { value: "audio", label: t.views.quality.audioOnly },
      ]
    : [];

  return (
    <div className="page page-editor">
      <div className="page-head">
        <h1>{text.title}</h1>
      </div>
      <div className="editor">
        <p className="page-intro">{text.intro}</p>
        <form className="editor-open" onSubmit={submit}>
          <input
            type="text"
            value={link}
            onChange={(e) => setLink(e.target.value)}
            placeholder={text.link.placeholder}
            aria-label={text.link.label}
            spellCheck={false}
            autoFocus={!source && !props.start}
          />
          <button type="submit" className="btn btn-primary" disabled={loading || !link.trim()}>
            {text.link.open}
          </button>
        </form>

        {error && (
          <p className="note note-error" role="alert">
            {error}
          </p>
        )}

        {!info && !loading && !error && (
          <div className="empty editor-empty">
            <Scissors size={34} strokeWidth={1.6} aria-hidden="true" className="empty-icon" />
            <h2>{text.empty.title}</h2>
            <p>{text.empty.text}</p>
          </div>
        )}

        {info && (
          <>
            <h2 className="editor-name" title={info.title}>
              {info.title}
            </h2>
            <div className={`editor-stage${source?.info.height && source.info.width && source.info.height > source.info.width ? " is-tall" : ""}`}>
              {canPlay && source?.video ? (
                <>
                  <video
                    ref={video}
                    key={source.video}
                    src={api.previewUrl(source.video)}
                    poster={info.thumbnail ?? undefined}
                    preload="metadata"
                    playsInline
                    // With its sound in a stream of its own, the picture's is silent.
                    muted={muted || !!source.audio}
                    onClick={toggle}
                    aria-label={text.player.region}
                  />
                  {source.audio && <audio ref={sound} key={source.audio} src={api.previewUrl(source.audio)} preload="auto" muted={muted} />}
                </>
              ) : info.thumbnail ? (
                <img src={info.thumbnail} alt="" referrerPolicy="no-referrer" />
              ) : (
                <span className="editor-blank" aria-hidden="true" />
              )}
              {loading && (
                <div className="editor-opening" role="status">
                  <span>{text.opening}</span>
                  <div className="bar bar-downloading bar-busy" />
                </div>
              )}
            </div>
            {source && !canPlay && <p className="note editor-note">{text.player.noPreview}</p>}
          </>
        )}

        {source && (
          <>
            <div className="editor-controls">
              <button
                type="button"
                className="icon-btn is-outlined"
                disabled={!canPlay}
                aria-label={playing ? text.player.pause : text.player.play}
                title={playing ? text.player.pause : text.player.play}
                onClick={toggle}
              >
                {playing ? <Pause size={17} strokeWidth={2} aria-hidden="true" /> : <Play size={17} strokeWidth={2} aria-hidden="true" />}
              </button>
              <button
                type="button"
                className="icon-btn is-outlined"
                disabled={!canPlay}
                aria-label={muted ? text.player.unmute : text.player.mute}
                title={muted ? text.player.unmute : text.player.mute}
                onClick={() => setMuted((now) => !now)}
              >
                {muted ? <VolumeX size={17} strokeWidth={2} aria-hidden="true" /> : <Volume2 size={17} strokeWidth={2} aria-hidden="true" />}
              </button>
              <span className="editor-clock" dir="ltr">
                <strong>{stamp(time)}</strong> / {formatDuration(length)}
              </span>
              <span className="spacer" />
              <button type="button" className="btn btn-small" title={text.timeline.setStartTitle} onClick={() => setEdge("start", time, { show: false, push: true })}>
                {text.timeline.setStart}
              </button>
              <button type="button" className="btn btn-small" title={text.timeline.setEndTitle} onClick={() => setEdge("end", time, { show: false, push: true })}>
                {text.timeline.setEnd}
              </button>
              <button type="button" className="btn btn-small" disabled={!canPlay} title={text.player.playClipTitle} onClick={playClip}>
                <Repeat size={15} strokeWidth={2} aria-hidden="true" /> {text.player.playClip}
              </button>
            </div>

            {/* Time runs left to right in every language. */}
            <div className="editor-timeline" dir="ltr">
              <div className="clip-track" ref={track} {...drag("time")}>
                <span className="clip-chosen" style={{ insetInlineStart: share(start), width: `calc(${share(end)} - ${share(start)})` }} />
                <span className="clip-playhead" style={{ insetInlineStart: share(time) }} />
                <button
                  type="button"
                  role="slider"
                  className="clip-handle is-start"
                  style={{ insetInlineStart: share(start) }}
                  aria-label={text.timeline.start}
                  aria-orientation="horizontal"
                  aria-valuemin={0}
                  aria-valuemax={Math.round(length)}
                  aria-valuenow={Math.round(start)}
                  aria-valuetext={stamp(start)}
                  title={text.timeline.start}
                  onKeyDown={edgeKeys("start")}
                  {...drag("start")}
                />
                <button
                  type="button"
                  role="slider"
                  className="clip-handle is-end"
                  style={{ insetInlineStart: share(end) }}
                  aria-label={text.timeline.end}
                  aria-orientation="horizontal"
                  aria-valuemin={0}
                  aria-valuemax={Math.round(length)}
                  aria-valuenow={Math.round(end)}
                  aria-valuetext={stamp(end)}
                  title={text.timeline.end}
                  onKeyDown={edgeKeys("end")}
                  {...drag("end")}
                />
              </div>
              <div className="clip-scale" aria-hidden="true">
                <span>0:00</span>
                <span>{formatDuration(length)}</span>
              </div>
            </div>

            <div className="editor-part">
              {(["start", "end"] as const).map((edge) => (
                <label key={edge} className="editor-time">
                  <span>{edge === "start" ? text.fields.start : text.fields.end}</span>
                  <input
                    type="text"
                    inputMode="decimal"
                    dir="ltr"
                    value={typed[edge] ?? stamp(edge === "start" ? start : end)}
                    onChange={(e) => setTyped((now) => ({ ...now, [edge]: e.target.value }))}
                    onBlur={() => commit(edge)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") commit(edge);
                    }}
                    spellCheck={false}
                  />
                </label>
              ))}
              <p className="editor-length">
                <span>{text.fields.length}</span>
                <strong dir="ltr">{stamp(end - start)}</strong>
              </p>
            </div>

            <div className="editor-output">
              <div className="video-choices" role="radiogroup" aria-label={text.quality}>
                {choices.map((option) => (
                  <button
                    key={option.value}
                    type="button"
                    role="radio"
                    aria-checked={choice === option.value}
                    className={`video-choice${choice === option.value ? " is-on" : ""}`}
                    onClick={() => setChoice(option.value)}
                  >
                    {option.label}
                  </button>
                ))}
              </div>
              <label className="toggle editor-exact">
                <input type="checkbox" checked={exact} onChange={(e) => setExact(e.target.checked)} />
                <span className="toggle-dot" aria-hidden="true" />
                <span>
                  {text.exact}
                  <small>{exact ? text.exactOn : text.exactOff}</small>
                </span>
              </label>
            </div>

            <div className="editor-go">
              <span className="editor-summary">{text.summary(stamp(end - start), choices.find((c) => c.value === choice)?.label ?? "")}</span>
              <button type="button" className="btn btn-primary" disabled={busy || end - start < SHORTEST} onClick={download}>
                <Download size={16} strokeWidth={2.2} aria-hidden="true" /> {text.download}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

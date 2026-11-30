// Share File: a page of sessions. A session is one link with its QR code;
// files and folders on this computer are put into it and taken out of it,
// and whoever opens the link downloads what it holds: a single file as it
// is, anything else as one .zip. Another session is another link, to give
// to someone else. Nothing is uploaded: the app itself answers the links on
// the local network and sends the files from where they lie
// (src-tauri/src/share.rs), so an ordinary browser downloads them.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Copy, File as FileGlyph, Folder, FolderOpen, Plus, QrCode as QrGlyph, X } from "lucide-react";
import { encode } from "uqr";
import { api, formatBytes, type SharedItem, type ShareSession } from "./api";
import { t } from "./i18n";
import { Modal, useApp } from "./ui";

/** A path as it is pasted: a drive or a share on Windows, a rooted path elsewhere; quotes allowed. */
const looksLikePath = (text: string) => /^["']?(?:[a-z]:[\\/]|\\\\|\/)[^\r\n]+$/i.test(text.trim());

/** The QR code of a link: dark squares on white whatever the theme, as
 *  cameras read it that way, with the quiet edge the code needs drawn in. */
function QrCode({ text, label }: { text: string; label: string }) {
  const { size, path } = useMemo(() => {
    const qr = encode(text, { ecc: "M", border: 3 });
    let d = "";
    for (let row = 0; row < qr.size; row++) {
      // Squares side by side are drawn as one bar.
      for (let col = 0; col < qr.size; col++) {
        if (!qr.data[row][col]) continue;
        let end = col;
        while (end + 1 < qr.size && qr.data[row][end + 1]) end++;
        d += `M${col} ${row}h${end - col + 1}v1h-${end - col + 1}z`;
        col = end;
      }
    }
    return { size: qr.size, path: d };
  }, [text]);
  return (
    <svg viewBox={`0 0 ${size} ${size}`} role="img" aria-label={label} shapeRendering="crispEdges">
      <rect width={size} height={size} fill="#ffffff" />
      <path d={path} fill="#000000" />
    </svg>
  );
}

/** Breaks text into lines no wider than `max`: between words where it can,
 *  inside one where it must (a link has no spaces). */
function wrapText(ctx: CanvasRenderingContext2D, text: string, max: number): string[] {
  const lines: string[] = [];
  let line = "";
  for (const word of text.split(/\s+/).filter(Boolean)) {
    const joined = line ? `${line} ${word}` : word;
    if (ctx.measureText(joined).width <= max) {
      line = joined;
      continue;
    }
    if (line) lines.push(line);
    line = "";
    for (const letter of word) {
      if (line && ctx.measureText(line + letter).width > max) {
        lines.push(line);
        line = "";
      }
      line += letter;
    }
  }
  if (line) lines.push(line);
  return lines;
}

/** What a session gives, as said to whoever gets its link: the one thing, or how many. */
const titleOf = (s: ShareSession) => (s.items.length === 1 ? s.items[0].name : t.share.items(s.items.length));

/** How much a session holds, in a few words: a file's size; for a zip,
 *  how many files and their size together. */
const holds = (s: ShareSession) => (s.zip ? `${t.share.files(s.files)} · ${formatBytes(s.size)}` : formatBytes(s.size));

/** A session as one picture: what it gives and how much, its QR code, and the
 *  link written out beneath, so the code and the link travel together into a
 *  chat or a mail. Dark on white, like the code on the page. */
async function sharePicture(s: ShareSession): Promise<Blob> {
  const scan = s.zip ? t.share.scanZip : t.share.scan;
  const open = t.share.orOpen;
  const WIDTH = 720;
  const PAD = 48;
  const inner = WIDTH - PAD * 2;
  const sans = '"Segoe UI", system-ui, -apple-system, sans-serif';
  const mono = 'ui-monospace, "Cascadia Mono", Consolas, Menlo, monospace';
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no canvas");

  const qr = encode(s.url, { ecc: "M", border: 3 });
  // Whole pixels to a square, so the code stays sharp.
  const cell = Math.max(4, Math.floor(480 / qr.size));
  const side = cell * qr.size;

  // Run twice: once to learn how tall the picture is, once to draw it.
  const lay = (draw: boolean) => {
    let y = PAD;
    const write = (text: string, font: string, color: string, leading: number, most = Infinity) => {
      ctx.font = font;
      let lines = wrapText(ctx, text, inner);
      if (lines.length > most) {
        lines = lines.slice(0, most);
        lines[most - 1] = `${[...lines[most - 1]].slice(0, -1).join("")}…`;
      }
      for (const line of lines) {
        if (draw) {
          ctx.fillStyle = color;
          ctx.fillText(line, WIDTH / 2, y + leading / 2);
        }
        y += leading;
      }
    };
    write(titleOf(s), `600 30px ${sans}`, "#111111", 40, 2);
    write(holds(s), `20px ${sans}`, "#5c5c5c", 30);
    y += 14;
    if (draw) {
      const left = Math.round((WIDTH - side) / 2);
      ctx.fillStyle = "#000000";
      for (let row = 0; row < qr.size; row++) {
        for (let col = 0; col < qr.size; col++) {
          if (qr.data[row][col]) ctx.fillRect(left + col * cell, y + row * cell, cell, cell);
        }
      }
    }
    y += side + 14;
    write(scan, `20px ${sans}`, "#5c5c5c", 28);
    y += 14;
    write(open, `20px ${sans}`, "#5c5c5c", 28);
    y += 4;
    // The link on one line where it can be: smaller letters before a break.
    ctx.font = `600 21px ${mono}`;
    const letters = Math.max(16, Math.min(21, Math.floor((21 * inner) / ctx.measureText(s.url).width)));
    write(s.url, `600 ${letters}px ${mono}`, "#111111", 30);
    return y + PAD;
  };

  const height = lay(false);
  canvas.width = WIDTH;
  canvas.height = height;
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, WIDTH, height);
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  lay(true);
  return new Promise((resolve, reject) => canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error("no picture"))), "image/png"));
}

/** A card on the page: one session, which is one link. A session just
 *  added has no link until something is put into it. */
interface Card {
  key: number;
  /** The session's key, once it has a link. */
  id: string | null;
}

export function ShareView(props: { takeDrops: (take: ((paths: string[]) => void) | null) => void }) {
  const { actions } = useApp();
  const [sessions, setSessions] = useState<ShareSession[]>([]);
  const [cards, setCards] = useState<Card[]>([]);
  /** The card that takes what is dropped on the window or pasted. */
  const [active, setActive] = useState<number | null>(null);
  /** The cards something is being put into. */
  const [busy, setBusy] = useState<number[]>([]);
  const [errors, setErrors] = useState<Record<number, string>>({});
  /** The card whose QR code is shown large. */
  const [large, setLarge] = useState<number | null>(null);
  const nextKey = useRef(1);
  /** Sessions being started: each belongs to the card that started it. */
  const starting = useRef(0);
  const working = useRef(new Set<number>());
  const cardsNow = useRef(cards);
  cardsNow.current = cards;
  const activeNow = useRef(active);
  activeNow.current = active;

  /** Takes the sessions as they now are: every session has its card, a
   *  card whose session ended goes, and there is always a card to start with. */
  const settle = useCallback((list: ShareSession[]) => {
    setSessions(list);
    setCards((old) => {
      const kept = old.filter((c) => c.id === null || list.some((s) => s.id === c.id));
      const unknown = starting.current > 0 ? [] : list.filter((s) => !kept.some((c) => c.id === s.id));
      const all = [...kept, ...unknown.map((s): Card => ({ key: nextKey.current++, id: s.id }))];
      return all.length > 0 ? all : [{ key: nextKey.current++, id: null }];
    });
  }, []);

  // The sessions, kept up to date: a download counted, a session ended.
  // They are read again when the window comes back to the front or the
  // network returns, as the computer's address (and so every link) may
  // have changed.
  useEffect(() => {
    const read = () => api.shares().then(settle).catch(() => {});
    read();
    const unlisten = api.onShares(settle);
    window.addEventListener("focus", read);
    window.addEventListener("online", read);
    return () => {
      unlisten.then((f) => f());
      window.removeEventListener("focus", read);
      window.removeEventListener("online", read);
    };
  }, [settle]);

  /** Puts files and folders into a card's session; the first ones start
   *  the session, and with it its link. All of them go in, or none. */
  const put = useCallback(
    async (key: number, paths: string[]) => {
      const wanted = paths.map((p) => p.trim()).filter(Boolean);
      const card = cardsNow.current.find((c) => c.key === key);
      if (!card || wanted.length === 0 || working.current.has(key)) return;
      working.current.add(key);
      setBusy((old) => [...old, key]);
      setErrors((old) => {
        const rest = { ...old };
        delete rest[key];
        return rest;
      });
      try {
        if (card.id) {
          await api.addToShare(card.id, wanted);
        } else {
          starting.current++;
          try {
            const made = await api.newShare(wanted);
            setCards((old) => old.filter((c) => c.id !== made.id).map((c) => (c.key === key ? { ...c, id: made.id } : c)));
          } finally {
            starting.current--;
          }
        }
        settle(await api.shares());
        actions.toast(t.share.add.done, "info");
      } catch (e) {
        setErrors((old) => ({ ...old, [key]: String(e) }));
      }
      working.current.delete(key);
      setBusy((old) => old.filter((k) => k !== key));
    },
    [actions, settle],
  );

  /** The card that takes drops and pasted paths: the one last touched, or the last one. */
  const target = useCallback(() => {
    const all = cardsNow.current;
    return (all.find((c) => c.key === activeNow.current) ?? all[all.length - 1])?.key ?? -1;
  }, []);

  // Files dropped on the window while this page shows go into a session.
  const takeDrops = useRef(props.takeDrops);
  takeDrops.current = props.takeDrops;
  useEffect(() => {
    takeDrops.current((paths) => void put(target(), paths));
    return () => takeDrops.current(null);
  }, [put, target]);

  // So do pasted paths; several files copied "as path" come one to a line.
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      const at = e.target;
      const typing = at instanceof HTMLElement && (at.isContentEditable || at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !at.readOnly));
      if (e.defaultPrevented || typing) return;
      const lines = (e.clipboardData?.getData("text") ?? "")
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      if (lines.length === 0 || !lines.every(looksLikePath)) return;
      e.preventDefault();
      void put(target(), lines);
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [put, target]);

  async function pick(card: Card, folder: boolean) {
    const picked = await (folder ? api.pickFolders() : api.pickFiles(t.share.add.pickTitle)).catch(() => [] as string[]);
    void put(card.key, picked);
  }

  async function takeOut(s: ShareSession, item: SharedItem) {
    try {
      settle(await api.removeFromShare(s.id, item.path));
    } catch (e) {
      actions.toast(String(e), "error");
    }
  }

  /** Another session: another card, whose link is made when something is put into it. */
  function addSession() {
    const key = nextKey.current++;
    setCards((old) => [...old, { key, id: null }]);
    setActive(key);
  }

  /** Ends a session: its link stops working and its card goes. */
  async function removeSession(card: Card, name: string) {
    if (!card.id) {
      setCards((old) => old.filter((c) => c.key !== card.key));
      return;
    }
    try {
      settle(await api.stopShare(card.id));
      actions.toast(t.share.removed(name), "info");
    } catch (e) {
      actions.toast(String(e), "error");
    }
  }

  /** The code and the link together: one picture of both on the clipboard,
   *  with the link as its text. Where the clipboard takes no pictures, the
   *  link alone is copied, and said to be. */
  async function copyBoth(s: ShareSession) {
    const done = await actions.copyPicture(sharePicture(s), s.url, t.share.both);
    if (!done) actions.copy(s.url, t.share.link);
  }

  const text = t.share;
  const sessionOf = (card: Card) => sessions.find((s) => s.id === card.id) ?? null;
  const activeKey = (cards.find((c) => c.key === active) ?? cards[cards.length - 1])?.key;
  const shownAt = cards.findIndex((c) => c.key === large);
  const shown = shownAt < 0 ? null : sessionOf(cards[shownAt]);

  return (
    <div className="page page-share">
      <div className="page-head">
        <h1>{text.title}</h1>
      </div>
      <div className="share">
        <p className="page-intro">{text.intro}</p>

        {sessions.some((s) => s.local_only) && (
          <p className="note note-error" role="status">
            {text.localOnly}
          </p>
        )}

        <h2 className="share-heading">
          {text.sessions} <span className="chip-count">{cards.length}</span>
        </h2>
        <ul className="share-list">
          {cards.map((card, at) => {
            const name = text.session(at + 1);
            const found = sessionOf(card);
            // A session that was emptied keeps its link, but there is nothing to give by it.
            const s = found && found.items.length > 0 ? found : null;
            const adding = busy.includes(card.key);
            return (
              <li key={card.key} className={`share-card${card.key === activeKey ? " is-active" : ""}`} onPointerDown={() => setActive(card.key)} onFocus={() => setActive(card.key)}>
                {s ? (
                  <button type="button" className="share-qr" title={text.enlarge(name)} aria-label={text.enlarge(name)} onClick={() => setLarge(card.key)}>
                    <QrCode text={s.url} label={text.qrOf(name)} />
                  </button>
                ) : (
                  <div className="share-qr share-qr-none" aria-hidden="true">
                    <QrGlyph size={36} strokeWidth={1.4} />
                  </div>
                )}
                <div className="share-body">
                  <div className="share-top">
                    <h3 className="share-name">{name}</h3>
                    {(found || cards.length > 1) && (
                      <button type="button" className="btn btn-small btn-danger" onClick={() => removeSession(card, name)}>
                        {text.removeSession}
                      </button>
                    )}
                  </div>
                  <p className="share-meta">{s ? `${text.items(s.items.length)} · ${holds(s)} · ${text.downloads(s.downloads)}` : text.emptySession}</p>
                  {s && (
                    <>
                      <div className="share-link">
                        <input type="text" className="mono" readOnly value={s.url} aria-label={text.linkOf(name)} onFocus={(e) => e.currentTarget.select()} />
                        <button type="button" className="btn btn-primary" onClick={() => actions.copy(s.url, text.link)}>
                          <Copy size={15} strokeWidth={2} aria-hidden="true" /> {text.copy}
                        </button>
                      </div>
                      {s.zip && <p className="share-hint">{text.asZip(s.name)}</p>}
                      <ul className="share-items" aria-label={text.itemsOf(name)}>
                        {s.items.map((item) => (
                          <li key={item.path}>
                            {item.folder ? <Folder size={13} strokeWidth={2} aria-hidden="true" /> : <FileGlyph size={13} strokeWidth={2} aria-hidden="true" />}
                            <span className="share-item-name" title={item.path}>
                              {item.name}
                            </span>
                            <span className="share-item-size">{item.folder ? `${text.files(item.files)} · ${formatBytes(item.size)}` : formatBytes(item.size)}</span>
                            <button type="button" className="share-item-out" title={text.takeOut(item.name)} aria-label={text.takeOut(item.name)} onClick={() => takeOut(s, item)}>
                              <X size={13} strokeWidth={2.2} aria-hidden="true" />
                            </button>
                          </li>
                        ))}
                      </ul>
                    </>
                  )}
                  {errors[card.key] && (
                    <p className="note note-error" role="alert">
                      {errors[card.key]}
                    </p>
                  )}
                  <div className="share-foot">
                    <button type="button" className="btn btn-small" onClick={() => pick(card, false)} disabled={adding}>
                      <FileGlyph size={14} strokeWidth={2} aria-hidden="true" /> {text.add.files}
                    </button>
                    <button type="button" className="btn btn-small" onClick={() => pick(card, true)} disabled={adding}>
                      <FolderOpen size={14} strokeWidth={2} aria-hidden="true" /> {text.add.folder}
                    </button>
                    <span className="spacer" />
                    {s && (
                      <button type="button" className="btn btn-small" title={text.copyBothHint} onClick={() => copyBoth(s)}>
                        <QrGlyph size={14} strokeWidth={2} aria-hidden="true" /> {text.copyBoth}
                      </button>
                    )}
                  </div>
                  {card.key === activeKey && <p className="share-drops">{text.dropsHere}</p>}
                </div>
              </li>
            );
          })}
        </ul>

        <div className="share-new">
          <button type="button" className="btn" onClick={addSession}>
            <Plus size={15} strokeWidth={2.2} aria-hidden="true" /> {text.addSession}
          </button>
          <span>{text.addSessionHint}</span>
        </div>

        <p className="share-reach">
          {text.reach} {text.firewall}
        </p>
      </div>

      {shown && (
        <Modal
          title={text.session(shownAt + 1)}
          onClose={() => setLarge(null)}
          footer={
            <>
              <span className="spacer" />
              <button type="button" className="btn" title={text.copyBothHint} onClick={() => copyBoth(shown)}>
                <QrGlyph size={15} strokeWidth={2} aria-hidden="true" /> {text.copyBoth}
              </button>
              <button type="button" className="btn btn-primary" data-autofocus onClick={() => actions.copy(shown.url, text.link)}>
                <Copy size={15} strokeWidth={2} aria-hidden="true" /> {text.copy}
              </button>
            </>
          }
        >
          <div className="share-large">
            <div className="share-qr-large">
              <QrCode text={shown.url} label={text.qrOf(text.session(shownAt + 1))} />
            </div>
            <p>{shown.zip ? text.scanZip : text.scan}</p>
            <p className="mono selectable break">{shown.url}</p>
          </div>
        </Modal>
      )}
    </div>
  );
}

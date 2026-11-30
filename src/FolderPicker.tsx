// The app's own folder picker. Wherever the app asks for a folder (where to
// save, what to share, where a schedule's files go), this dialog opens in
// place of the system's, so choosing a folder looks and works like the
// rest of the app: the user's places and drives down the side, the way to
// the folder across the top, its folders in the middle, and the path
// itself to type or paste. A new folder can be made on the spot.
//
// Any part of the app gets it through `api.pickFolder` / `api.pickFolders`;
// the host below is mounted once and shows the dialog when one is asked for.

import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { ArrowUp, Check, ChevronRight, Download, FileText, Film, Folder, FolderPlus, HardDrive, Home, Image, Monitor, Music, type LucideIcon } from "lucide-react";
import { api, hostFolderPicker, type FolderAsk, type FolderListing, type FolderRef, type Place } from "./api";
import { t } from "./i18n";
import { IconBtn, Modal } from "./ui";

const PLACE_ICON: Record<Place["kind"], LucideIcon> = {
  home: Home,
  desktop: Monitor,
  documents: FileText,
  downloads: Download,
  pictures: Image,
  videos: Film,
  music: Music,
  drive: HardDrive,
};

/** Mounted once: shows the picker whenever any part of the app asks for a folder. */
export function FolderPickerHost() {
  const [ask, setAsk] = useState<FolderAsk | null>(null);
  const asked = useRef<FolderAsk | null>(null);

  useEffect(() => {
    hostFolderPicker((next) => {
      // One at a time: an earlier question is answered with nothing.
      asked.current?.done([]);
      asked.current = next;
      setAsk(next);
    });
    return () => hostFolderPicker(null);
  }, []);

  if (!ask) return null;
  return (
    <FolderPicker
      ask={ask}
      onDone={(paths) => {
        asked.current = null;
        setAsk(null);
        ask.done(paths);
      }}
    />
  );
}

function FolderPicker({ ask, onDone }: { ask: FolderAsk; onDone: (paths: string[]) => void }) {
  const text = t.picker;
  const [places, setPlaces] = useState<Place[]>([]);
  const [listing, setListing] = useState<FolderListing | null>(null);
  const [opening, setOpening] = useState(true);
  const [error, setError] = useState<string | null>(null);
  /** The path as it stands in the field, which may be typed over. */
  const [typed, setTyped] = useState("");
  /** The folder the keyboard or a click rests on. */
  const [marked, setMarked] = useState<string | null>(null);
  /** With several to choose: the folders chosen so far, from wherever. */
  const [picked, setPicked] = useState<FolderRef[]>([]);
  /** The name of a folder being made, while it is being typed. */
  const [naming, setNaming] = useState<string | null>(null);
  const list = useRef<HTMLUListElement>(null);
  const way = useRef<HTMLDivElement>(null);
  /** Only the folder asked for last is shown, however slowly an earlier one answers. */
  const turn = useRef(0);

  const go = useCallback(async (path: string, mark?: string): Promise<boolean> => {
    const mine = ++turn.current;
    setOpening(true);
    try {
      const found = await api.browseFolder(path);
      if (mine !== turn.current) return true;
      setListing(found);
      setTyped(found.path);
      setMarked(mark ?? null);
      setError(null);
      setNaming(null);
      return true;
    } catch (e) {
      if (mine === turn.current) setError(String(e));
      return false;
    } finally {
      if (mine === turn.current) setOpening(false);
    }
  }, []);

  // Starts where the asker points; if that is gone, in the user's own folder.
  useEffect(() => {
    api.browsePlaces().then(setPlaces).catch(() => {});
    void go(ask.start ?? "").then((there) => {
      if (!there && ask.start) void go("");
    });
  }, [ask, go]);

  // The end of the way is the folder shown: kept in view when the way is long.
  useEffect(() => {
    way.current?.scrollTo({ left: way.current.scrollWidth });
  }, [listing]);

  // The marked folder stays in view as the keyboard moves over the list.
  useEffect(() => {
    if (marked) list.current?.querySelector<HTMLElement>('[aria-selected="true"], .is-marked')?.scrollIntoView({ block: "nearest" });
  }, [marked]);

  const folders = listing?.folders ?? [];
  const isPicked = (path: string) => picked.some((p) => p.path === path);
  const toggle = (folder: FolderRef) => setPicked((old) => (old.some((p) => p.path === folder.path) ? old.filter((p) => p.path !== folder.path) : [...old, folder]));

  function onListKey(e: ReactKeyboardEvent) {
    const at = folders.findIndex((f) => f.path === marked);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (folders.length === 0) return;
      const next = e.key === "ArrowDown" ? Math.min(at + 1, folders.length - 1) : Math.max(at - 1, 0);
      setMarked(folders[at < 0 ? 0 : next].path);
    } else if (e.key === "Enter" && at >= 0) {
      e.preventDefault();
      void go(folders[at].path);
    } else if (e.key === " " && at >= 0 && ask.multiple) {
      e.preventDefault();
      toggle(folders[at]);
    } else if (e.key === "Backspace" && listing?.parent) {
      e.preventDefault();
      void go(listing.parent, listing.path);
    }
  }

  async function create() {
    if (!listing || naming === null) return;
    try {
      const made = await api.makeFolder(listing.path, naming);
      await go(listing.path, made);
    } catch (e) {
      setError(String(e));
    }
  }

  // What the main button gives: the chosen ones; with none, the folder
  // marked; with none marked, the folder that is open.
  const markedFolder = folders.find((f) => f.path === marked) ?? null;
  const single: FolderRef | null = markedFolder ?? (listing ? { name: listing.name, path: listing.path } : null);
  const many = ask.multiple && picked.length > 0;
  const choose = () => onDone(many ? picked.map((p) => p.path) : single ? [single.path] : []);

  return (
    <Modal
      wide
      title={ask.multiple ? text.titleMany : text.title}
      onClose={() => onDone([])}
      footer={
        <>
          <button type="button" className="btn" onClick={() => setNaming("")} disabled={!listing || naming !== null}>
            <FolderPlus size={15} strokeWidth={2} aria-hidden="true" /> {text.newFolder}
          </button>
          <span className="spacer fp-note" role="status">
            {listing && listing.files > 0 ? text.files(listing.files) : ""}
          </span>
          <button type="button" className="btn" onClick={() => onDone([])}>
            {text.cancel}
          </button>
          <button type="button" className="btn btn-primary" onClick={choose} disabled={!single && !many}>
            <Check size={15} strokeWidth={2.2} aria-hidden="true" />
            <span className="fp-choose">{many ? text.chooseMany(picked.length) : text.choose(single?.name ?? "")}</span>
          </button>
        </>
      }
    >
      <div className="fp">
        <nav className="fp-places" aria-label={text.placesLabel}>
          {places.map((place) => {
            const Icon = PLACE_ICON[place.kind];
            const here = listing?.path === place.path;
            return (
              <button key={place.path} type="button" className={here ? "is-here" : undefined} onClick={() => void go(place.path)}>
                <Icon size={15} strokeWidth={1.9} aria-hidden="true" />
                <span>{place.kind === "drive" ? place.name : text.places[place.kind]}</span>
              </button>
            );
          })}
        </nav>

        <div className="fp-main">
          <div className="fp-top">
            <IconBtn icon={ArrowUp} label={text.up} outlined onClick={() => listing?.parent && void go(listing.parent, listing.path)} />
            <div className="fp-way" ref={way} role="group" aria-label={text.wayLabel}>
              {(listing?.crumbs ?? []).map((crumb, at, all) => (
                <span key={crumb.path} className="fp-step">
                  {at > 0 && <ChevronRight size={13} strokeWidth={2} aria-hidden="true" />}
                  {at === all.length - 1 ? (
                    <strong>{crumb.name}</strong>
                  ) : (
                    <button type="button" onClick={() => void go(crumb.path, all[at + 1]?.path)}>
                      {crumb.name}
                    </button>
                  )}
                </span>
              ))}
            </div>
          </div>

          <ul
            ref={list}
            className={`fp-list${opening ? " is-opening" : ""}`}
            role="listbox"
            tabIndex={0}
            data-autofocus
            aria-label={text.foldersLabel(listing?.name ?? "")}
            aria-multiselectable={ask.multiple || undefined}
            onKeyDown={onListKey}
          >
            {naming !== null && (
              <li className="fp-new">
                <FolderPlus size={16} strokeWidth={1.8} aria-hidden="true" />
                <input
                  type="text"
                  value={naming}
                  placeholder={text.newName}
                  aria-label={text.newName}
                  autoFocus
                  spellCheck={false}
                  onChange={(e) => setNaming(e.target.value)}
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") void create();
                    if (e.key === "Escape") setNaming(null);
                  }}
                />
                <button type="button" className="btn btn-small" onClick={() => void create()} disabled={!naming.trim()}>
                  {text.create}
                </button>
                <button type="button" className="btn btn-small" onClick={() => setNaming(null)}>
                  {text.cancel}
                </button>
              </li>
            )}
            {folders.map((folder) => {
              const chosen = ask.multiple ? isPicked(folder.path) : marked === folder.path;
              return (
                <li
                  key={folder.path}
                  role="option"
                  aria-selected={chosen}
                  className={`fp-row${marked === folder.path ? " is-marked" : ""}${chosen ? " is-chosen" : ""}`}
                  onClick={() => {
                    setMarked(folder.path);
                    if (ask.multiple) toggle(folder);
                  }}
                  onDoubleClick={() => void go(folder.path)}
                >
                  {ask.multiple && (
                    <span className="fp-check" aria-hidden="true">
                      {chosen && <Check size={12} strokeWidth={3} />}
                    </span>
                  )}
                  <Folder size={16} strokeWidth={1.8} aria-hidden="true" />
                  <span className="fp-name">{folder.name}</span>
                  <button
                    type="button"
                    className="fp-open"
                    title={text.open(folder.name)}
                    aria-label={text.open(folder.name)}
                    tabIndex={-1}
                    onClick={(e) => {
                      e.stopPropagation();
                      void go(folder.path);
                    }}
                  >
                    <ChevronRight size={15} strokeWidth={2} aria-hidden="true" />
                  </button>
                </li>
              );
            })}
            {listing && folders.length === 0 && naming === null && <li className="fp-empty">{text.empty}</li>}
          </ul>

          {error && (
            <p className="note note-error" role="alert">
              {error}
            </p>
          )}

          <input
            type="text"
            className="fp-path mono"
            value={typed}
            placeholder={text.pathHint}
            aria-label={text.pathLabel}
            title={text.pathHint}
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void go(typed);
              }
            }}
          />
        </div>
      </div>
    </Modal>
  );
}

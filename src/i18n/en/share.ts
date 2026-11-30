/* English text of the Share File page (src/Share.tsx). */
import { plural } from "../format";

export const share = {
  title: "Share File",
  intro:
    "A session is one link and QR code for the files you put in it. They download straight from this computer: nothing is uploaded.",
  /** What each card is called: "Session 2". */
  session: (n: number) => `Session ${n}`,
  /** In a session with nothing in it yet. */
  emptySession: "Add files or a folder to get a link and QR code.",
  /** Under the cards: another session, which is another link. */
  addSession: "Add session",
  addSessionHint: "A new session has a link of its own, to share with someone else",
  removeSession: "Remove session",
  removed: (name: string) => `${name} is no longer shared`,
  /** Putting files and folders into a session. */
  add: {
    files: "Add files",
    folder: "Add folder",
    done: "Added to the session",
    pickTitle: "Choose files to share",
  },
  /** In the session that takes what is dropped on the window or pasted. */
  dropsHere: "Or drop them anywhere on this window.",
  /** What a session gives. */
  items: (n: number) => plural(n, { one: "# item", other: "# items" }),
  itemsOf: (name: string) => `What ${name} gives`,
  files: (n: number) => plural(n, { one: "# file", other: "# files" }),
  takeOut: (name: string) => `Take ${name} out of this session`,
  downloads: (n: number) => (n === 0 ? "Not downloaded yet" : plural(n, { one: "Downloaded # time", other: "Downloaded # times" })),
  /** In a session's one-line summary, when it downloads as a zip: "3 items · 1.7 GB · one .zip". */
  oneZip: "one .zip",
  /** Said when that summary is pointed at: the name the zip downloads by. */
  asZip: (name: string) => `Downloads as ${name}.zip, with every folder inside it kept.`,
  /** The switch that lets links open from other networks, and what it says in each state. */
  internet: {
    label: "Share over the internet",
    off: "Off: links open only on the same Wi-Fi or network. On: they open from anywhere, through Cloudflare's free tunnel.",
    starting: "Getting the tunnel ready… The first time, Cloudflare's helper is downloaded (about 55 MB).",
    on: "Links open from any network. Files pass through Cloudflare on their way and are not kept there.",
    failed: (why: string) => `${why}. Links still open on the same Wi-Fi or network.`,
  },
  /** Who a link reaches, said under the list. */
  reachAnywhere: "A link works from any network for as long as RushDownload stays open and this stays on. Turning it off, or closing the app, ends the links made with it.",
  reach: "A link works for anyone on the same Wi-Fi or network as this computer, for as long as RushDownload stays open.",
  firewall: "If a link does not open on another device, allow RushDownload on private networks when Windows Firewall asks.",
  localOnly: "This computer is not connected to a network, so these links only open on this computer for now.",
  /** The name of what "Copy link" copies, for the toast: "Link copied". */
  link: "Link",
  /** The word over the two copy marks, and what each mark says when pointed at. */
  copyLabel: "Copy",
  copy: "Copy link",
  /** Copies one picture holding the QR code and the link, to paste into a chat or a mail. */
  copyBoth: "Copy QR code with link",
  /** The name of what "Copy QR and link" copies, for the toast: "QR code and link copied". */
  both: "QR code and link",
  /** Written on that picture, over the link. */
  orOpen: "Or open this link on the same network:",
  orOpenAnywhere: "Or open this link:",
  qrOf: (name: string) => `QR code of ${name}`,
  enlarge: (name: string) => `Show the QR code of ${name} larger`,
  scan: "Scan it with a phone's camera to download the file.",
  scanZip: "Scan it with a phone's camera to download it as a .zip.",
};

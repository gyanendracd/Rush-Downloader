/* English text of the Share File page (src/Share.tsx). */
import { plural } from "../format";

export const share = {
  title: "Share File",
  intro:
    "Each session is one link with its QR code. Put files and folders into a session and whoever opens its link downloads them, straight from this computer: nothing is uploaded and there is nothing to install. Add another session for a separate link to give to someone else.",
  /** The heading over the cards, and what each card is called: "Session 2". */
  sessions: "Sessions",
  session: (n: number) => `Session ${n}`,
  /** In a session with nothing in it yet. */
  emptySession: "Add files or a folder to get this session's link and QR code.",
  /** Under the cards: another session, which is another link. */
  addSession: "Add session",
  addSessionHint: "A new session has a link of its own, to share with someone else.",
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
  dropsHere: "Files and folders dropped on this window, or pasted as paths, are added to this session.",
  /** What a session gives. */
  items: (n: number) => plural(n, { one: "# item", other: "# items" }),
  itemsOf: (name: string) => `What ${name} gives`,
  files: (n: number) => plural(n, { one: "# file", other: "# files" }),
  takeOut: (name: string) => `Take ${name} out of this session`,
  downloads: (n: number) => (n === 0 ? "Not downloaded yet" : plural(n, { one: "Downloaded # time", other: "Downloaded # times" })),
  /** Under a link that downloads as a zip: the name it downloads by. */
  asZip: (name: string) => `Downloads as ${name}.zip, with every folder inside it kept.`,
  /** Who a link reaches, said under the list. */
  reach: "A link works for anyone on the same Wi-Fi or network as this computer, for as long as RushDownload stays open.",
  firewall: "If a link does not open on another device, allow RushDownload on private networks when Windows Firewall asks.",
  localOnly: "This computer is not connected to a network, so these links only open on this computer for now.",
  /** The name of what "Copy link" copies, for the toast: "Link copied". */
  link: "Link",
  linkOf: (name: string) => `Link of ${name}`,
  copy: "Copy link",
  /** Copies one picture holding the QR code and the link, to paste into a chat or a mail. */
  copyBoth: "Copy QR and link",
  copyBothHint: "Copy the QR code and the link as one picture, ready to paste into a chat or a mail",
  /** The name of what "Copy QR and link" copies, for the toast: "QR code and link copied". */
  both: "QR code and link",
  /** Written on that picture, over the link. */
  orOpen: "Or open this link on the same network:",
  qrOf: (name: string) => `QR code of ${name}`,
  enlarge: (name: string) => `Show the QR code of ${name} larger`,
  scan: "Scan it with a phone's camera to download the file.",
  scanZip: "Scan it with a phone's camera to download it as a .zip.",
};

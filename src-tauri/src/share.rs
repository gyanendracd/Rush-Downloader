//! Sharing a file or a folder from this computer with whoever is given its link.
//!
//! Nothing is uploaded anywhere. The app answers on the local network and
//! sends the file straight from where it lies on disk, so a link is ready
//! the moment a file is picked, whatever its size. Whoever opens the link
//! (or scans its QR code) gets the file as an ordinary browser download, and
//! can pause and carry on, since parts of the file can be asked for.
//!
//! Each shared file gets a link with a long random key in it, and only such
//! a link is answered: there is no list of what is shared and no way to ask
//! for any other path, as the path sent is never read as one. A link works
//! while the app is open, for devices that can reach this computer (the same
//! Wi-Fi or cable); stopping a share ends it at once. The app starts
//! listening only when the first file is shared.
//!
//! A folder is shared as one .zip, made as it is sent: its link downloads
//! the zip, and unpacking it gives the folder back as it was, folders
//! within it and all. Links kept inside the folder that lead elsewhere
//! (symlinks, junctions) are left out of it.
//!
//! What is shared is kept in sessions. A session is one link: it gives the
//! files and folders put into it, and more can be put in or taken out while
//! the link stays as it is. A session with a single file downloads that
//! file; with anything else it downloads as one .zip with each thing in it.
//! Another session is another link, to give to someone else. A session
//! that was emptied keeps its link, which gives nothing until something is
//! put in again.
//!
//! By themselves the links work on the local network. Turned on by the
//! user, a tunnel (tunnel.rs) gives them an address that opens anywhere;
//! what is answered, and to which links, stays exactly the same.

use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// The port links are made with, so they stay the same from one run to the
/// next; another one is taken when it is in use.
pub const PORT: u16 = 38952;

const MAX_HEAD: usize = 16 * 1024;
/// Downloads answered at once, at most; one download may use several.
const MAX_CONNECTIONS: usize = 64;
/// Sessions shared at once, at most.
const MAX_SHARES: usize = 200;
/// Files one session may give, those in the folders within its folders counted in.
const MAX_FOLDER_FILES: u64 = 50_000;

/// One file or folder of a session.
#[derive(Clone)]
struct Part {
    path: PathBuf,
    /// Its name in the share, unlike any other part's: what it downloads
    /// by, and what it is called in the zip.
    name: String,
    /// For a folder: all its files together, when it was added.
    size: u64,
    /// For a folder: how many files it held when it was added.
    files: Option<u64>,
}

/// A session: one link, and the files and folders it gives.
struct Entry {
    /// The random key in the link.
    id: String,
    parts: Vec<Part>,
    created_at: u64,
    downloads: u64,
}

impl Entry {
    /// A single file downloads as it is; anything else as one .zip.
    fn zip(&self) -> bool {
        match self.parts.as_slice() {
            [] => false,
            [one] => one.files.is_some(),
            _ => true,
        }
    }

    /// What the link downloads by; a zip adds ".zip" to it.
    fn name(&self) -> String {
        match self.parts.as_slice() {
            [] => "share".into(),
            [one] => one.name.clone(),
            [first, rest @ ..] => format!("{} and {} more", first.name, rest.len()),
        }
    }
}

/// How many files these parts hold, those inside folders counted in.
fn files_in(parts: &[Part]) -> u64 {
    parts.iter().map(|part| part.files.unwrap_or(1)).sum()
}

/// One file or folder of a session, as the interface shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SharedItem {
    pub name: String,
    pub path: String,
    pub folder: bool,
    pub size: u64,
    /// How many files a folder holds, those in the folders within it counted in.
    pub files: u64,
}

/// A session, as the interface shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shared {
    pub id: String,
    /// What the link downloads by; a zip adds ".zip" to it.
    pub name: String,
    /// The files and folders the link gives, in the order they were added.
    pub items: Vec<SharedItem>,
    /// Everything it gives, together.
    pub size: u64,
    /// How many files it gives, those inside folders counted in.
    pub files: u64,
    /// It downloads as one .zip: a folder, or several things together.
    /// Not said of a session with nothing in it.
    pub zip: bool,
    pub url: String,
    pub created_at: u64,
    /// Times it was sent from its first byte to the end of what was asked.
    pub downloads: u64,
    /// No network was found, so the link only works on this computer.
    pub local_only: bool,
}

#[derive(Default)]
struct State {
    /// Set once the app listens.
    port: Option<u16>,
    /// While a tunnel carries the links beyond this network (tunnel.rs):
    /// the address links are made with, "https://….trycloudflare.com".
    public: Option<String>,
    entries: Vec<Entry>,
}

type Notify = Box<dyn Fn(Vec<Shared>) + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    notify: Mutex<Option<Notify>>,
    connections: AtomicUsize,
}

impl Inner {
    /// The sessions shared now, in the order they were started.
    fn list(&self) -> Vec<Shared> {
        let address = lan_address();
        let host = address.unwrap_or(Ipv4Addr::LOCALHOST);
        let state = self.state.lock().unwrap();
        let Some(port) = state.port else { return Vec::new() };
        // Through a tunnel, a link opens from any network; without one, on this network.
        let base = state.public.clone().unwrap_or_else(|| format!("http://{host}:{port}"));
        let local_only = state.public.is_none() && address.is_none();
        state
            .entries
            .iter()
            .map(|e| Shared {
                id: e.id.clone(),
                name: e.name(),
                items: e
                    .parts
                    .iter()
                    .map(|part| SharedItem {
                        name: part.name.clone(),
                        path: part.path.display().to_string(),
                        folder: part.files.is_some(),
                        size: part.size,
                        files: part.files.unwrap_or(1),
                    })
                    .collect(),
                size: e.parts.iter().map(|part| part.size).sum(),
                files: files_in(&e.parts),
                zip: e.zip(),
                url: format!("{base}/s/{}", e.id),
                created_at: e.created_at,
                downloads: e.downloads,
                local_only,
            })
            .collect()
    }

    fn changed(&self) {
        let list = self.list();
        if let Some(notify) = self.notify.lock().unwrap().as_ref() {
            notify(list);
        }
    }

    /// The share with this key as it now is, after telling of the change.
    fn told(&self, id: &str) -> Result<Shared, String> {
        let list = self.list();
        let made = list.iter().find(|s| s.id == id).cloned().ok_or("That could not be shared")?;
        if let Some(notify) = self.notify.lock().unwrap().as_ref() {
            notify(list);
        }
        Ok(made)
    }
}

/// The sessions shared from this computer.
#[derive(Clone)]
pub struct Shares(Arc<Inner>);

impl Shares {
    pub fn new() -> Shares {
        Shares(Arc::new(Inner { state: Mutex::new(State::default()), notify: Mutex::new(None), connections: AtomicUsize::new(0) }))
    }

    /// Calls back with the list whenever it changes (something shared or
    /// stopped, a download counted).
    pub fn on_change(&self, notify: impl Fn(Vec<Shared>) + Send + Sync + 'static) {
        *self.0.notify.lock().unwrap() = Some(Box::new(notify));
    }

    pub fn list(&self) -> Vec<Shared> {
        self.0.list()
    }

    /// Starts answering links, the first time something is shared.
    fn listening(&self, state: &mut State) -> Result<(), String> {
        if state.port.is_none() {
            state.port = Some(listen(&self.0)?);
        }
        Ok(())
    }

    /// The port links are answered on, for a tunnel to be pointed at;
    /// answering starts now if it had not.
    pub fn port(&self) -> Result<u16, String> {
        let mut state = self.0.state.lock().unwrap();
        self.listening(&mut state)?;
        state.port.ok_or_else(|| "Sharing could not start on this computer".to_string())
    }

    /// Sets the address links are made with while a tunnel carries them
    /// beyond this network; `None` when there is none, and links are the
    /// local network's again.
    pub fn set_public(&self, base: Option<String>) {
        let changed = {
            let mut state = self.0.state.lock().unwrap();
            let changed = state.public != base;
            state.public = base;
            changed
        };
        if changed {
            self.0.changed();
        }
    }

    /// Starts a session: a link of its own that gives these files and
    /// folders. Nothing is shared unless all of them can be.
    pub fn open(&self, paths: &[String]) -> Result<Shared, String> {
        // Looked at before the list is held, as a folder takes a moment.
        let parts = joined(Vec::new(), parts(paths)?)?;
        if parts.is_empty() {
            return Err("Choose what to share".into());
        }
        let id = {
            let mut state = self.0.state.lock().unwrap();
            if state.entries.len() >= MAX_SHARES {
                return Err(format!("{MAX_SHARES} sessions are shared already. Remove one first"));
            }
            self.listening(&mut state)?;
            let id = random_key();
            tracing::info!(parts = parts.len(), files = files_in(&parts), "sharing a session");
            state.entries.push(Entry { id: id.clone(), parts, created_at: now(), downloads: 0 });
            id
        };
        self.0.told(&id)
    }

    /// Puts files and folders into a session: its link stays as it is and
    /// gives them too. What it has already is not put in twice. Nothing is
    /// put in unless all of it can be.
    pub fn add_to(&self, id: &str, paths: &[String]) -> Result<Shared, String> {
        // Looked at before the list is held, as a folder takes a moment.
        let fresh = parts(paths)?;
        {
            let mut state = self.0.state.lock().unwrap();
            let entry = state.entries.iter_mut().find(|e| e.id == id).ok_or("This session is not shared any more")?;
            entry.parts = joined(entry.parts.clone(), fresh)?;
        }
        self.0.told(id)
    }

    /// Takes one file or folder out of a session. A session left with
    /// nothing keeps its link, which gives nothing until more is put in.
    pub fn remove_from(&self, id: &str, path: &str) {
        let removed = {
            let mut state = self.0.state.lock().unwrap();
            let Some(entry) = state.entries.iter_mut().find(|e| e.id == id) else { return };
            let before = entry.parts.len();
            entry.parts.retain(|part| part.path.display().to_string() != path);
            entry.parts.len() != before
        };
        if removed {
            self.0.changed();
        }
    }

    /// Ends a session: its link answers nothing from now on.
    pub fn stop(&self, id: &str) {
        let removed = {
            let mut state = self.0.state.lock().unwrap();
            let before = state.entries.len();
            state.entries.retain(|e| e.id != id);
            state.entries.len() != before
        };
        if removed {
            tracing::info!("ended a session");
            self.0.changed();
        }
    }
}

/// Looks at a path to share: a file that can be read, or a folder with
/// files in it.
fn part(text: &str) -> Result<Part, String> {
    let path = PathBuf::from(typed_path(text));
    if path.as_os_str().is_empty() {
        return Err("Enter the path of the file or folder to share".into());
    }
    let meta = std::fs::metadata(&path).map_err(|_| format!("Nothing was found at {}", path.display()))?;
    let (size, files) = if meta.is_dir() {
        // Looked through once now, so the app can say how much it holds
        // and a folder too large to share says so here.
        let held = files_under(&path, "")
            .ok_or_else(|| format!("That folder holds more than {MAX_FOLDER_FILES} files. Share a smaller folder"))?;
        if held.is_empty() {
            return Err("That folder has no files to share".into());
        }
        (held.iter().map(|file| file.size).sum(), Some(held.len() as u64))
    } else if meta.is_file() {
        // Opened once now, so a file that cannot be read says so here and
        // not to whoever follows the link.
        std::fs::File::open(&path).map_err(|e| format!("The file could not be opened: {e}"))?;
        (meta.len(), None)
    } else {
        return Err("That cannot be shared. Choose a file or a folder".into());
    };
    let fallback = if files.is_some() { "folder" } else { "file" };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| fallback.into());
    Ok(Part { path, name, size, files })
}

/// Looks at several paths; the first that cannot be shared says which it is.
fn parts(paths: &[String]) -> Result<Vec<Part>, String> {
    let wanted: Vec<&String> = paths.iter().filter(|path| !typed_path(path).is_empty()).collect();
    wanted
        .iter()
        .map(|path| part(path).map_err(|why| if wanted.len() > 1 { format!("{}: {why}", typed_path(path)) } else { why }))
        .collect()
}

/// The parts a link has with more put to them: one it has already is not
/// put twice, and each gets a name no other has. Refused when together they
/// hold more files than one link may.
fn joined(mut parts: Vec<Part>, fresh: Vec<Part>) -> Result<Vec<Part>, String> {
    for mut part in fresh {
        if parts.iter().any(|old| old.path == part.path) {
            continue;
        }
        part.name = unlike(part.name, part.files.is_some(), &parts);
        parts.push(part);
    }
    if files_in(&parts) > MAX_FOLDER_FILES {
        return Err(format!("That is more than {MAX_FOLDER_FILES} files for one session. Share them in separate sessions"));
    }
    Ok(parts)
}

/// A name no other part of the share has, whatever the case of its
/// letters: "photos (2)", "a (2).txt".
fn unlike(name: String, folder: bool, taken: &[Part]) -> String {
    let free = |name: &str| !taken.iter().any(|part| part.name.to_lowercase() == name.to_lowercase());
    if free(&name) {
        return name;
    }
    let (stem, ending) = match name.rfind('.') {
        Some(at) if !folder && at > 0 => name.split_at(at),
        _ => (name.as_str(), ""),
    };
    (2..).map(|n| format!("{stem} ({n}){ending}")).find(|made| free(made)).unwrap_or_default()
}

/// A path as typed or pasted: Explorer's "Copy as path" wraps it in quotes.
fn typed_path(text: &str) -> &str {
    let text = text.trim();
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return text[1..text.len() - 1].trim();
        }
    }
    text
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// 128 random bits, as 32 letters and digits.
fn random_key() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).expect("the system's random numbers");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// This computer's address on the local network. Asking which address a
/// packet to some other machine would leave from sends nothing. A home or
/// office address is preferred to any other (a VPN's, say), as that is the
/// one the devices around can reach.
fn lan_address() -> Option<Ipv4Addr> {
    let mut first = None;
    for target in ["8.8.8.8:80", "192.168.255.254:9", "10.255.255.254:9", "172.31.255.254:9"] {
        let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { continue };
        if socket.connect(target).is_err() {
            continue;
        }
        let Ok(std::net::SocketAddr::V4(local)) = socket.local_addr() else { continue };
        let ip = *local.ip();
        if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() {
            continue;
        }
        if ip.is_private() {
            return Some(ip);
        }
        first.get_or_insert(ip);
    }
    first
}

/* ---------- answering links ---------- */

#[derive(Debug, PartialEq)]
struct Request {
    method: String,
    path: String,
    range: Option<String>,
}

/// Reads a request's first lines. Anything oversized or malformed is dropped.
fn read_request(stream: &mut impl Read) -> Option<Request> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if data.len() > MAX_HEAD {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&data[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.split(['?', '#']).next()?.to_string();
    let mut range = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        if name.trim().eq_ignore_ascii_case("range") {
            range = Some(value.trim().to_string());
        }
    }
    Some(Request { method, path, range })
}

/// The part of a file a request asks for.
#[derive(Debug, PartialEq)]
enum Span {
    Whole,
    /// First and last byte, both counted in.
    Part(u64, u64),
    /// Nothing of the file lies where it asks.
    Outside,
}

/// Reads a `Range` header. One that asks for several parts, or makes no
/// sense, is answered with the whole file, as the rules for it say.
fn span(range: Option<&str>, size: u64) -> Span {
    let Some(spec) = range.and_then(|r| r.trim().strip_prefix("bytes=")) else { return Span::Whole };
    if spec.contains(',') {
        return Span::Whole;
    }
    let Some((from, to)) = spec.split_once('-') else { return Span::Whole };
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() {
        // "-500": the last 500 bytes.
        let Ok(last) = to.parse::<u64>() else { return Span::Whole };
        if last == 0 || size == 0 {
            return Span::Outside;
        }
        return Span::Part(size.saturating_sub(last), size - 1);
    }
    let Ok(start) = from.parse::<u64>() else { return Span::Whole };
    if start >= size {
        return Span::Outside;
    }
    if to.is_empty() {
        return Span::Part(start, size - 1);
    }
    match to.parse::<u64>() {
        Ok(end) if end >= start => Span::Part(start, end.min(size - 1)),
        _ => Span::Whole,
    }
}

/// The header that names the file for the browser saving it: a plain name
/// for old browsers, and the real one for the rest.
fn disposition(name: &str) -> String {
    let plain: String = name.chars().map(|c| if c == ' ' || (c.is_ascii_graphic() && c != '"' && c != '\\') { c } else { '_' }).collect();
    let mut exact = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            exact.push(byte as char);
        } else {
            exact.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{exact}")
}

fn refuse(stream: &mut TcpStream, status: &str, extra: &str, why: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{extra}Connection: close\r\n\r\n",
        why.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(why.as_bytes());
    let _ = stream.flush();
}

fn serve(mut stream: TcpStream, inner: &Inner) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let Some(request) = read_request(&mut stream) else { return };
    // The link's key picks what is shared; nothing else in the request does.
    let key = request.path.strip_prefix("/s/").and_then(|rest| rest.split('/').next()).unwrap_or_default();
    let found = {
        let state = inner.state.lock().unwrap();
        state.entries.iter().find(|e| !key.is_empty() && e.id == key).map(|e| {
            let parts: Vec<(PathBuf, String)> = e.parts.iter().map(|part| (part.path.clone(), part.name.clone())).collect();
            (e.zip(), e.name(), parts)
        })
    };
    let Some((zip, name, parts)) = found else {
        return refuse(&mut stream, "404 Not Found", "", "This link is not shared any more.");
    };
    let head_only = match request.method.as_str() {
        "GET" => false,
        "HEAD" => true,
        _ => return refuse(&mut stream, "405 Method Not Allowed", "Allow: GET, HEAD\r\n", "This link only gives a file to download."),
    };
    let sent = match parts.as_slice() {
        [] => return refuse(&mut stream, "404 Not Found", "", "Nothing is shared by this link yet."),
        [(path, _)] if !zip => send_file(&mut stream, path, &name, request.range.as_deref(), head_only),
        _ => send_zip(&mut stream, &parts, &name, head_only),
    };
    if sent {
        let counted = {
            let mut state = inner.state.lock().unwrap();
            state.entries.iter_mut().find(|e| e.id == key).map(|e| e.downloads += 1).is_some()
        };
        if counted {
            inner.changed();
        }
    }
}

/// Sends a file, or the part of it asked for. `true` for a download to
/// count: however many pieces a file is fetched in, the piece that starts it
/// is the one counted, once it was sent to its end.
fn send_file(stream: &mut TcpStream, path: &Path, name: &str, range: Option<&str>, head_only: bool) -> bool {
    let opened = std::fs::File::open(path).and_then(|file| file.metadata().map(|meta| (file, meta)));
    let (mut file, size) = match opened {
        Ok((file, meta)) if meta.is_file() => (file, meta.len()),
        _ => {
            refuse(stream, "404 Not Found", "", "The file is no longer where it was on the computer sharing it.");
            return false;
        }
    };
    let (status, start, end) = match span(range, size) {
        Span::Whole => ("200 OK", 0, size),
        Span::Part(first, last) => ("206 Partial Content", first, last + 1),
        Span::Outside => {
            refuse(stream, "416 Range Not Satisfiable", &format!("Content-Range: bytes */{size}\r\n"), "The file has nothing there.");
            return false;
        }
    };
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nContent-Disposition: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n",
        end - start,
        disposition(name)
    );
    if status.starts_with("206") {
        head.push_str(&format!("Content-Range: bytes {start}-{}/{size}\r\n", end - 1));
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).is_err() || head_only {
        return false;
    }
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut left = end - start;
    let mut buf = vec![0u8; 256 * 1024];
    while left > 0 {
        let want = left.min(buf.len() as u64) as usize;
        let n = match file.read(&mut buf[..want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if stream.write_all(&buf[..n]).is_err() {
            return false;
        }
        left -= n as u64;
    }
    let _ = stream.flush();
    // A download manager first asks for the file's first byte alone, to
    // learn its size: that is not a download.
    let asking = end == 1 && size > 1;
    left == 0 && start == 0 && !asking
}

/* ---------- a shared folder ----------
 *
 * A folder goes out as one .zip, made as it is sent: nothing is put
 * together on disk first, so its link is ready at once however large the
 * folder is. The files are stored as they are, not compressed. A stored
 * file takes exactly its own size, so the length of the whole zip is known
 * before its first byte is sent and the browser shows how far the download
 * is. Each file's checksum is only known once it was read, so it follows
 * the file (a "data descriptor") and stands in the directory at the zip's
 * end. Files and zips past 4 GB are written the Zip64 way. Unpacked, the
 * zip gives the folder back as it was, folders within it and all. */

/// One thing a folder holds.
struct Item {
    name: String,
    path: PathBuf,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// What a folder holds. Links to elsewhere (symlinks, junctions) are left
/// out, so nothing outside a shared folder is ever sent with it; so is
/// anything that is neither a file nor a folder, and a name that is not text.
fn items(dir: &Path) -> std::io::Result<Vec<Item>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else { continue };
        let meta = entry.metadata().ok();
        found.push(Item {
            name,
            path: entry.path(),
            dir: kind.is_dir(),
            size: if kind.is_dir() { 0 } else { meta.as_ref().map_or(0, |m| m.len()) },
            modified: meta.and_then(|m| m.modified().ok()),
        });
    }
    Ok(found)
}

/// One file of a shared folder, with its name in the zip: the folder's own
/// name, the folders on the way to the file, and the file's name, joined
/// by "/".
struct Listed {
    path: PathBuf,
    name: String,
    size: u64,
    modified: Option<SystemTime>,
}

/// Every file under a folder, those in the folders within it too, by name.
/// `top`: the folder's own name, which every name in the zip starts with.
/// `None` when there are more files than one share may hold.
fn files_under(root: &Path, top: &str) -> Option<Vec<Listed>> {
    let mut found = Vec::new();
    let mut waiting = vec![(root.to_path_buf(), format!("{top}/"))];
    while let Some((dir, prefix)) = waiting.pop() {
        // A folder that cannot be read is passed over, like one that is empty.
        for item in items(&dir).unwrap_or_default() {
            let name = format!("{prefix}{}", item.name);
            if item.dir {
                waiting.push((item.path, format!("{name}/")));
            } else if found.len() as u64 >= MAX_FOLDER_FILES {
                return None;
            } else if name.len() <= u16::MAX as usize {
                // A zip has two bytes for the length of a name.
                found.push(Listed { path: item.path, name, size: item.size, modified: item.modified });
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Some(found)
}

/// Sizes and places from this on do not fit the zip's own four bytes.
const BIG: u64 = 0xFFFF_FFFF;
/// The checksum follows the file; names are UTF-8.
const ZIP_FLAGS: u16 = 0x0808;

fn le16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn le32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn le64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// A file's time the way a zip keeps it: the time on this computer's clock,
/// to two seconds, in the years 1980 to 2107.
fn dos_time(modified: Option<SystemTime>) -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let Some(when) = modified.map(chrono::DateTime::<chrono::Local>::from) else { return (0, 0x21) };
    if !(1980..=2107).contains(&when.year()) {
        return (0, 0x21);
    }
    let time = (when.hour() << 11) | (when.minute() << 5) | (when.second() / 2);
    let date = ((when.year() as u32 - 1980) << 9) | (when.month() << 5) | when.day();
    (time as u16, date as u16)
}

/// What stands before a file in the zip.
fn zip_local(file: &Listed) -> Vec<u8> {
    let big = file.size >= BIG;
    let (time, date) = dos_time(file.modified);
    let short = file.size.min(BIG) as u32;
    let mut out = Vec::with_capacity(50 + file.name.len());
    le32(&mut out, 0x0403_4b50);
    le16(&mut out, if big { 45 } else { 20 });
    le16(&mut out, ZIP_FLAGS);
    le16(&mut out, 0);
    le16(&mut out, time);
    le16(&mut out, date);
    le32(&mut out, 0);
    le32(&mut out, short);
    le32(&mut out, short);
    le16(&mut out, file.name.len() as u16);
    le16(&mut out, if big { 20 } else { 0 });
    out.extend_from_slice(file.name.as_bytes());
    if big {
        le16(&mut out, 1);
        le16(&mut out, 16);
        le64(&mut out, file.size);
        le64(&mut out, file.size);
    }
    out
}

/// What follows a file in the zip: its checksum, known now it was read.
fn zip_after(size: u64, crc: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    le32(&mut out, 0x0807_4b50);
    le32(&mut out, crc);
    if size >= BIG {
        le64(&mut out, size);
        le64(&mut out, size);
    } else {
        le32(&mut out, size as u32);
        le32(&mut out, size as u32);
    }
    out
}

/// A file's line in the directory at the zip's end. `start`: where the
/// file's own head stands in the zip.
fn zip_central(file: &Listed, start: u64, crc: u32) -> Vec<u8> {
    let (big, far) = (file.size >= BIG, start >= BIG);
    let extra: u16 = if big || far { 4 + if big { 16 } else { 0 } + if far { 8 } else { 0 } } else { 0 };
    let (time, date) = dos_time(file.modified);
    let short = file.size.min(BIG) as u32;
    let mut out = Vec::with_capacity(80 + file.name.len());
    le32(&mut out, 0x0201_4b50);
    le16(&mut out, 45);
    le16(&mut out, if big || far { 45 } else { 20 });
    le16(&mut out, ZIP_FLAGS);
    le16(&mut out, 0);
    le16(&mut out, time);
    le16(&mut out, date);
    le32(&mut out, crc);
    le32(&mut out, short);
    le32(&mut out, short);
    le16(&mut out, file.name.len() as u16);
    le16(&mut out, extra);
    le16(&mut out, 0);
    le16(&mut out, 0);
    le16(&mut out, 0);
    le32(&mut out, 0);
    le32(&mut out, start.min(BIG) as u32);
    out.extend_from_slice(file.name.as_bytes());
    if big || far {
        le16(&mut out, 1);
        le16(&mut out, extra - 4);
        if big {
            le64(&mut out, file.size);
            le64(&mut out, file.size);
        }
        if far {
            le64(&mut out, start);
        }
    }
    out
}

/// The zip's last lines: where its directory stands and how many files it names.
fn zip_end(files: u64, directory_at: u64, directory_len: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(98);
    if files >= 0xFFFF || directory_at >= BIG || directory_len >= BIG {
        le32(&mut out, 0x0606_4b50);
        le64(&mut out, 44);
        le16(&mut out, 45);
        le16(&mut out, 45);
        le32(&mut out, 0);
        le32(&mut out, 0);
        le64(&mut out, files);
        le64(&mut out, files);
        le64(&mut out, directory_len);
        le64(&mut out, directory_at);
        le32(&mut out, 0x0706_4b50);
        le32(&mut out, 0);
        le64(&mut out, directory_at + directory_len);
        le32(&mut out, 1);
    }
    le32(&mut out, 0x0605_4b50);
    le16(&mut out, 0);
    le16(&mut out, 0);
    le16(&mut out, files.min(0xFFFF) as u16);
    le16(&mut out, files.min(0xFFFF) as u16);
    le32(&mut out, directory_len.min(BIG) as u32);
    le32(&mut out, directory_at.min(BIG) as u32);
    le16(&mut out, 0);
    out
}

/// Where everything stands in a zip of these files, worked out before any
/// of it is written.
struct ZipPlan {
    /// Where each file's head stands.
    starts: Vec<u64>,
    directory_at: u64,
    directory_len: u64,
    /// The length of the whole zip.
    len: u64,
}

fn zip_plan(files: &[Listed]) -> ZipPlan {
    let mut starts = Vec::with_capacity(files.len());
    let (mut at, mut directory_len) = (0u64, 0u64);
    for file in files {
        // The checksum does not change how long anything is.
        directory_len += zip_central(file, at, 0).len() as u64;
        starts.push(at);
        at += zip_local(file).len() as u64 + file.size + zip_after(file.size, 0).len() as u64;
    }
    let end = zip_end(files.len() as u64, at, directory_len).len() as u64;
    ZipPlan { starts, directory_at: at, directory_len, len: at + directory_len + end }
}

/// Writes the zip. A file that went away, cannot be read or became shorter
/// ends it with an error, and the zip is then left short of the length it
/// was said to have: the browser shows a failed download, not a damaged zip
/// that looks whole. A file that grew is sent as long as it was.
fn write_zip(out: &mut impl Write, files: &[Listed], plan: &ZipPlan) -> std::io::Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut directory = Vec::with_capacity(plan.directory_len as usize);
    for (file, start) in files.iter().zip(&plan.starts) {
        out.write_all(&zip_local(file))?;
        let mut from = std::fs::File::open(&file.path)?;
        let mut crc = crc32fast::Hasher::new();
        let mut left = file.size;
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            let n = from.read(&mut buf[..want])?;
            if n == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "a file became shorter while it was sent"));
            }
            crc.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            left -= n as u64;
        }
        let crc = crc.finalize();
        out.write_all(&zip_after(file.size, crc))?;
        directory.extend_from_slice(&zip_central(file, *start, crc));
    }
    out.write_all(&directory)?;
    out.write_all(&zip_end(files.len() as u64, plan.directory_at, plan.directory_len))?;
    out.flush()
}

/// Sends what a link gives as one .zip: a folder, named after it, or
/// several files and folders, each by its name in the share. `true` once
/// all of it was sent, for the download to count.
fn send_zip(stream: &mut TcpStream, parts: &[(PathBuf, String)], name: &str, head_only: bool) -> bool {
    // Each part as it is now; one that went away is left out of the zip.
    let mut files = Vec::new();
    for (path, name) in parts {
        let Ok(meta) = std::fs::metadata(path) else { continue };
        if meta.is_dir() {
            let Some(held) = files_under(path, name) else {
                refuse(stream, "404 Not Found", "", "The folder now holds too many files to send as one.");
                return false;
            };
            files.extend(held);
        } else if meta.is_file() {
            files.push(Listed { path: path.clone(), name: name.clone(), size: meta.len(), modified: meta.modified().ok() });
        }
    }
    if files.is_empty() {
        refuse(stream, "404 Not Found", "", "What was shared is no longer where it was on the computer sharing it.");
        return false;
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let plan = zip_plan(&files);
    // Made as it is sent, so a part of it cannot be asked for: a stopped
    // download starts over.
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nContent-Disposition: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        plan.len,
        disposition(&format!("{name}.zip"))
    );
    if stream.write_all(head.as_bytes()).is_err() || head_only {
        return false;
    }
    match write_zip(stream, &files, &plan) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(share = name, "a zip was not sent whole: {e}");
            false
        }
    }
}

/// One connection being answered; counted while it lasts.
struct Answering(Arc<Inner>);

impl Drop for Answering {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts answering links; returns the port taken.
fn listen(inner: &Arc<Inner>) -> Result<u16, String> {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))
        .or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))
        .map_err(|e| format!("Sharing could not start on this computer: {e}"))?;
    let port = listener.local_addr().map_err(|e| format!("Sharing could not start on this computer: {e}"))?.port();
    tracing::info!(port, "listening for shared file links");
    let inner = inner.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if inner.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                inner.connections.fetch_sub(1, Ordering::SeqCst);
                let mut stream = stream;
                refuse(&mut stream, "503 Service Unavailable", "Retry-After: 5\r\n", "Too many downloads at once. Try again in a moment.");
                continue;
            }
            let answering = Answering(inner.clone());
            std::thread::spawn(move || serve(stream, &answering.0));
        }
    });
    Ok(port)
}

/* ---------- commands ---------- */

/// A new session: a link of its own for these files and folders. Off the
/// main thread, as a folder is looked through before its link is made.
#[tauri::command(async)]
pub fn new_share(shares: tauri::State<Shares>, paths: Vec<String>) -> Result<Shared, String> {
    shares.open(&paths)
}

/// More files and folders for a session.
#[tauri::command(async)]
pub fn add_to_share(shares: tauri::State<Shares>, id: String, paths: Vec<String>) -> Result<Shared, String> {
    shares.add_to(&id, &paths)
}

/// Takes one file or folder out of a session.
#[tauri::command]
pub fn remove_from_share(shares: tauri::State<Shares>, id: String, path: String) -> Vec<Shared> {
    shares.remove_from(&id, &path);
    shares.list()
}

#[tauri::command]
pub fn list_shares(shares: tauri::State<Shares>) -> Vec<Shared> {
    shares.list()
}

#[tauri::command]
pub fn stop_share(shares: tauri::State<Shares>, id: String) -> Vec<Shared> {
    shares.stop(&id);
    shares.list()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_read_as_the_part_it_asks_for() {
        assert_eq!(span(None, 100), Span::Whole);
        assert_eq!(span(Some("bytes=0-"), 100), Span::Part(0, 99));
        assert_eq!(span(Some("bytes=10-19"), 100), Span::Part(10, 19));
        assert_eq!(span(Some("bytes=90-500"), 100), Span::Part(90, 99));
        assert_eq!(span(Some("bytes=-30"), 100), Span::Part(70, 99));
        assert_eq!(span(Some("bytes=-500"), 100), Span::Part(0, 99));
        assert_eq!(span(Some("bytes=100-"), 100), Span::Outside);
        assert_eq!(span(Some("bytes=-0"), 100), Span::Outside);
        assert_eq!(span(Some("bytes=0-"), 0), Span::Outside);
        // Several parts, another unit, or nonsense: the whole file.
        assert_eq!(span(Some("bytes=0-9,20-29"), 100), Span::Whole);
        assert_eq!(span(Some("lines=1-2"), 100), Span::Whole);
        assert_eq!(span(Some("bytes=20-10"), 100), Span::Whole);
        assert_eq!(span(Some("bytes=x-"), 100), Span::Whole);
    }

    #[test]
    fn the_file_is_named_for_every_browser() {
        assert_eq!(disposition("report.pdf"), "attachment; filename=\"report.pdf\"; filename*=UTF-8''report.pdf");
        assert_eq!(disposition("my \"file\".txt"), "attachment; filename=\"my _file_.txt\"; filename*=UTF-8''my%20%22file%22.txt");
        assert_eq!(disposition("résumé\r\n.pdf"), "attachment; filename=\"r_sum___.pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9%0D%0A.pdf");
    }

    #[test]
    fn a_pasted_path_loses_its_quotes() {
        assert_eq!(typed_path("  \"C:\\Users\\me\\a b.zip\"  "), "C:\\Users\\me\\a b.zip");
        assert_eq!(typed_path("'/home/me/a.zip'"), "/home/me/a.zip");
        assert_eq!(typed_path("C:\\a.zip"), "C:\\a.zip");
        assert_eq!(typed_path("\""), "\"");
    }

    #[test]
    fn a_request_is_read_and_an_oversized_one_dropped() {
        let text = "GET /s/abc/name.zip?x=1 HTTP/1.1\r\nHost: 192.168.1.5:38952\r\nrange: bytes=5-\r\n\r\n";
        let request = read_request(&mut text.as_bytes()).unwrap();
        assert_eq!(request, Request { method: "GET".into(), path: "/s/abc/name.zip".into(), range: Some("bytes=5-".into()) });
        let huge = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD * 2));
        assert!(read_request(&mut huge.as_bytes()).is_none());
        assert!(read_request(&mut "GET /s/abc HTTP/1.1\r\n".as_bytes()).is_none());
    }

    /// Sends one request to the app on this computer; the answer's head and body.
    fn ask(port: u16, request: &str) -> (String, Vec<u8>) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&answer[..at]).into_owned(), answer[at + 4..].to_vec())
    }

    #[test]
    fn a_shared_file_downloads_from_its_link_until_it_is_stopped() {
        let dir = std::env::temp_dir().join(format!("rushdownload-share-{}", random_key()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hello world.bin");
        let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();

        let shares = Shares::new();
        let told = Arc::new(Mutex::new(Vec::new()));
        let seen = told.clone();
        shares.on_change(move |list| seen.lock().unwrap().push(list));

        // A folder with nothing in it, or nothing at all, is not shared.
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(shares.open(&[empty.display().to_string()]).unwrap_err().contains("no files"));
        assert!(shares.open(&[dir.join("missing.bin").display().to_string()]).is_err());
        assert!(shares.open(&[]).is_err());
        assert!(shares.list().is_empty());

        let made = shares.open(&[format!("\"{}\"", path.display())]).unwrap();
        assert_eq!((made.name.as_str(), made.size, made.downloads), ("hello world.bin", 300_000, 0));
        assert!(!made.zip && made.items.len() == 1 && !made.items[0].folder);
        assert_eq!(made.id.len(), 32);
        assert_eq!(shares.list().len(), 1);
        let port: u16 = made.url.split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap();
        assert!(made.url.ends_with(&format!(":{port}/s/{}", made.id)));

        // The whole file, named for the browser.
        let (head, body) = ask(port, &format!("GET /s/{} HTTP/1.1\r\nHost: x\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert!(head.contains("Content-Length: 300000"));
        assert!(head.contains("filename=\"hello world.bin\""));
        assert!(head.contains("Accept-Ranges: bytes"));
        assert_eq!(body, bytes);

        // A part of it, to carry on a paused download.
        let (head, body) = ask(port, &format!("GET /s/{} HTTP/1.1\r\nRange: bytes=299990-\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 206"), "{head}");
        assert!(head.contains("Content-Range: bytes 299990-299999/300000"));
        assert_eq!(body, &bytes[299_990..]);
        let (head, _) = ask(port, &format!("GET /s/{} HTTP/1.1\r\nRange: bytes=300000-\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 416"), "{head}");

        // Asking about it sends no file.
        let (head, body) = ask(port, &format!("HEAD /s/{} HTTP/1.1\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 200 OK") && body.is_empty());

        // Only the download from the file's start was counted.
        assert_eq!(shares.list()[0].downloads, 1);
        assert_eq!(told.lock().unwrap().last().unwrap()[0].downloads, 1);

        // Nothing but a link's key is answered.
        for wrong in ["/", "/s/", "/s/0000", &format!("/{}", made.id), "/s/../../Windows/win.ini"] {
            let (head, _) = ask(port, &format!("GET {wrong} HTTP/1.1\r\n\r\n"));
            assert!(head.starts_with("HTTP/1.1 404"), "{wrong}: {head}");
        }
        let (head, _) = ask(port, &format!("POST /s/{} HTTP/1.1\r\nContent-Length: 0\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 405"), "{head}");

        // A file that went away says so; a stopped share answers nothing.
        std::fs::remove_file(&path).unwrap();
        let (head, _) = ask(port, &format!("GET /s/{} HTTP/1.1\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        shares.stop(&made.id);
        assert!(shares.list().is_empty());
        let (head, body) = ask(port, &format!("GET /s/{} HTTP/1.1\r\n\r\n", made.id));
        assert!(head.starts_with("HTTP/1.1 404") && String::from_utf8_lossy(&body).contains("not shared"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a zip holds, read from the directory at its end as any
    /// unpacker does: each file's name, its bytes, and the checksum the
    /// directory gives for it.
    fn unzip(zip: &[u8]) -> Vec<(String, Vec<u8>, u32)> {
        let u16_at = |at: usize| u16::from_le_bytes(zip[at..at + 2].try_into().unwrap()) as usize;
        let u32_at = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap()) as usize;
        let end = zip.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50, "the zip's last lines");
        let (files, directory_len, mut at) = (u16_at(end + 10), u32_at(end + 12), u32_at(end + 16));
        assert_eq!(at + directory_len, end, "the directory ends where the last lines begin");
        let mut found = Vec::new();
        for _ in 0..files {
            assert_eq!(u32_at(at), 0x0201_4b50, "a line of the directory");
            assert_eq!((u16_at(at + 8), u16_at(at + 10)), (0x0808, 0), "stored, checksum after, names in UTF-8");
            let (crc, packed, size) = (u32_at(at + 16), u32_at(at + 20), u32_at(at + 24));
            let (name_len, extra_len, local) = (u16_at(at + 28), u16_at(at + 30), u32_at(at + 42));
            let name = String::from_utf8(zip[at + 46..at + 46 + name_len].to_vec()).unwrap();
            assert_eq!(packed, size);
            // The file's own head says the same, and its bytes follow it.
            assert_eq!(u32_at(local), 0x0403_4b50, "a file's head");
            assert_eq!(&zip[local + 30..local + 30 + u16_at(local + 26)], name.as_bytes());
            let data = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            let bytes = zip[data..data + size].to_vec();
            assert_eq!(u32_at(data + size), 0x0807_4b50, "the checksum after the file");
            assert_eq!((u32_at(data + size + 4), u32_at(data + size + 8)), (crc, size));
            found.push((name, bytes, crc as u32));
            at += 46 + name_len + extra_len;
        }
        assert_eq!(at, end);
        found
    }

    #[test]
    fn a_shared_folder_downloads_as_one_zip_that_gives_it_back() {
        let base = std::env::temp_dir().join(format!("rushdownload-share-{}", random_key()));
        let dir = base.join("Tom & Jerry's");
        std::fs::create_dir_all(dir.join("sub dir").join("deeper")).unwrap();
        std::fs::create_dir_all(dir.join("nothing here")).unwrap();
        let held: Vec<(&str, Vec<u8>)> = vec![
            ("Tom & Jerry's/a.txt", b"alpha".to_vec()),
            ("Tom & Jerry's/empty.bin", Vec::new()),
            ("Tom & Jerry's/sub dir/b #1.bin", (0..700_000u32).map(|i| (i % 249) as u8).collect()),
            ("Tom & Jerry's/sub dir/deeper/c é.bin", (0..70_000u32).map(|i| (i % 241) as u8).collect()),
        ];
        for (name, bytes) in &held {
            std::fs::write(name.split('/').fold(base.clone(), |at, part| at.join(part)), bytes).unwrap();
        }
        // What lies beside the shared folder must never be sent with it,
        // not even through a link kept inside it.
        std::fs::write(base.join("secret.txt"), b"secret").unwrap();
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_dir(&base, dir.join("out"));
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(&base, dir.join("out"));

        let shares = Shares::new();
        let made = shares.open(&[dir.display().to_string()]).unwrap();
        assert_eq!((made.name.as_str(), made.zip, made.files, made.size), ("Tom & Jerry's", true, 4, 770_005));
        assert!(made.items.len() == 1 && made.items[0].folder);
        let port: u16 = made.url.split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap();
        let id = &made.id;
        assert!(made.url.ends_with(&format!(":{port}/s/{id}")));

        // Asking about it says how long the zip is, and sends nothing.
        let (head, body) = ask(port, &format!("HEAD /s/{id} HTTP/1.1\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 200 OK") && body.is_empty(), "{head}");
        let said: usize = head.split("Content-Length: ").nth(1).unwrap().split("\r\n").next().unwrap().parse().unwrap();
        assert_eq!(shares.list()[0].downloads, 0);

        // The link downloads one zip, named after the folder, as long as it said.
        let (head, zip) = ask(port, &format!("GET /s/{id} HTTP/1.1\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 200 OK") && head.contains("Content-Type: application/zip"), "{head}");
        assert!(head.contains("filename=\"Tom & Jerry's.zip\""), "{head}");
        assert_eq!(zip.len(), said);
        // Unpacked, it is the folder as it was: every file in its place,
        // byte for byte, with the checksum an unpacker checks it by.
        let got = unzip(&zip);
        assert_eq!(got.len(), held.len());
        for ((name, bytes, crc), (held_name, held_bytes)) in got.iter().zip(&held) {
            assert_eq!(name, held_name);
            assert_eq!(bytes, held_bytes, "{name}");
            assert_eq!(*crc, crc32fast::hash(held_bytes), "{name}");
        }
        assert!(!zip.windows(6).any(|w| w == b"secret"));
        assert_eq!(shares.list()[0].downloads, 1);

        // A folder that went away says so; a stopped share answers nothing.
        std::fs::remove_dir_all(&dir).unwrap();
        let (head, _) = ask(port, &format!("GET /s/{id} HTTP/1.1\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        shares.stop(id);
        let (head, body) = ask(port, &format!("GET /s/{id} HTTP/1.1\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 404") && String::from_utf8_lossy(&body).contains("not shared"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_zip_past_four_gigabytes_is_laid_out_the_zip64_way() {
        let listed = |name: &str, size: u64| Listed { path: PathBuf::new(), name: name.into(), size, modified: None };
        // A small file, one past 4 GB, and one that starts past 4 GB.
        let files = [listed("d/a", 10), listed("d/big", BIG + 5), listed("d/c", 7)];
        let plan = zip_plan(&files);
        let small = 30 + 3 + 10 + 16;
        let big = 30 + 5 + 20 + (BIG + 5) + 24;
        assert_eq!(plan.starts, vec![0, small, small + big]);
        assert_eq!(plan.directory_at, small + big + 30 + 3 + 7 + 16);
        // In the directory: a plain line, one with the sizes written long,
        // one with its place written long.
        assert_eq!(plan.directory_len, (46 + 3) + (46 + 5 + 4 + 16) + (46 + 3 + 4 + 8));
        assert_eq!(plan.len, plan.directory_at + plan.directory_len + 56 + 20 + 22);
        let line = zip_central(&files[1], plan.starts[1], 0xDEAD_BEEF);
        assert_eq!(&line[20..28], &[0xFF; 8]);
        assert_eq!(&line[line.len() - 16..line.len() - 8], &(BIG + 5).to_le_bytes());
        let line = zip_central(&files[2], plan.starts[2], 1);
        assert_eq!(&line[42..46], &[0xFF; 4]);
        assert_eq!(&line[line.len() - 8..], &plan.starts[2].to_le_bytes());
        let end = zip_end(3, plan.directory_at, plan.directory_len);
        assert_eq!(&end[..4], &0x0606_4b50u32.to_le_bytes());
        assert_eq!(&end[48..56], &plan.directory_at.to_le_bytes());
        assert_eq!(&end[end.len() - 6..end.len() - 2], &[0xFF; 4]);
    }

    #[test]
    fn several_files_and_folders_share_one_link_and_more_is_added_to_it() {
        let base = std::env::temp_dir().join(format!("rushdownload-share-{}", random_key()));
        let at = |parts: &[&str]| parts.iter().fold(base.clone(), |at, part| at.join(part));
        let p = |parts: &[&str]| at(parts).display().to_string();
        for (parts, bytes) in [
            (&["a.txt"][..], &b"alpha"[..]),
            (&["one", "photos", "x.bin"][..], &b"xxx"[..]),
            (&["two", "Photos", "y.bin"][..], &b"yy"[..]),
            (&["other", "a.txt"][..], &b"beta"[..]),
            (&["later.txt"][..], &b"later"[..]),
        ] {
            std::fs::create_dir_all(at(parts).parent().unwrap()).unwrap();
            std::fs::write(at(parts), bytes).unwrap();
        }
        let shares = Shares::new();

        // Nothing is shared unless all of it can be, and what cannot says which it is.
        let refused = shares.open(&[p(&["a.txt"]), p(&["missing"])]).unwrap_err();
        assert!(refused.contains("missing"), "{refused}");
        assert!(shares.list().is_empty());

        // One link for a file and two folders of the same name; a path given twice counts once.
        let made = shares.open(&[p(&["a.txt"]), p(&["one", "photos"]), p(&["two", "Photos"]), p(&["a.txt"])]).unwrap();
        let names = |s: &Shared| s.items.iter().map(|item| item.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&made), ["a.txt", "photos", "Photos (2)"]);
        assert_eq!((made.name.as_str(), made.zip, made.files, made.size), ("a.txt and 2 more", true, 3, 10));
        assert_eq!(made.items.iter().map(|item| item.folder).collect::<Vec<_>>(), [false, true, true]);
        assert_eq!(shares.list().len(), 1);
        let port: u16 = made.url.split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap();
        let id = &made.id;

        // It downloads as one zip with each of them in it, in its own place.
        let (head, zip) = ask(port, &format!("GET /s/{id} HTTP/1.1\r\n\r\n"));
        assert!(head.contains("filename=\"a.txt and 2 more.zip\""), "{head}");
        let got: Vec<(String, Vec<u8>)> = unzip(&zip).into_iter().map(|(name, bytes, _)| (name, bytes)).collect();
        assert_eq!(
            got,
            [("Photos (2)/y.bin".to_string(), b"yy".to_vec()), ("a.txt".into(), b"alpha".to_vec()), ("photos/x.bin".into(), b"xxx".to_vec())]
        );

        // More is added to the same link; what it has already is not added twice.
        let more = shares.add_to(id, &[p(&["other", "a.txt"]), p(&["later.txt"]), p(&["a.txt"])]).unwrap();
        assert_eq!(more.url, made.url);
        assert_eq!(names(&more), ["a.txt", "photos", "Photos (2)", "a (2).txt", "later.txt"]);
        assert_eq!((more.files, more.name.as_str()), (5, "a.txt and 4 more"));
        let (_, zip) = ask(port, &format!("GET /s/{id} HTTP/1.1\r\n\r\n"));
        let got = unzip(&zip);
        assert_eq!(got.len(), 5);
        assert!(got.iter().any(|(name, bytes, _)| name == "a (2).txt" && bytes == b"beta"));
        assert!(shares.add_to(id, &[p(&["missing"])]).is_err());
        assert_eq!(shares.list()[0].items.len(), 5);

        // One of them is taken out again.
        shares.remove_from(id, &p(&["one", "photos"]));
        assert_eq!(names(&shares.list()[0]), ["a.txt", "Photos (2)", "a (2).txt", "later.txt"]);

        // Another session is another link. With one file it downloads the file;
        // given more, it keeps its link and downloads as a zip from then on.
        let single = shares.open(&[p(&["later.txt"])]).unwrap();
        assert!(!single.zip && single.id != made.id);
        assert_eq!(shares.list().iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [made.id.clone(), single.id.clone()]);
        let (head, body) = ask(port, &format!("GET /s/{} HTTP/1.1\r\n\r\n", single.id));
        assert!(head.contains("filename=\"later.txt\"") && body == b"later", "{head}");
        let grown = shares.add_to(&single.id, &[p(&["a.txt"])]).unwrap();
        assert!(grown.zip && grown.url == single.url);

        // A session left with nothing keeps its link, which gives nothing
        // until something is put in again.
        for item in &grown.items {
            shares.remove_from(&single.id, &item.path);
        }
        let emptied = shares.list().into_iter().find(|s| s.id == single.id).unwrap();
        assert!(emptied.items.is_empty() && !emptied.zip && emptied.url == single.url);
        let (head, _) = ask(port, &format!("GET /s/{} HTTP/1.1\r\n\r\n", single.id));
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        let again = shares.add_to(&single.id, &[p(&["a.txt"])]).unwrap();
        assert!(again.url == single.url && !again.zip);
        let (head, body) = ask(port, &format!("GET /s/{} HTTP/1.1\r\n\r\n", single.id));
        assert!(head.starts_with("HTTP/1.1 200 OK") && body == b"alpha", "{head}");

        // Ending a session ends its link, and only its own.
        shares.stop(&single.id);
        assert_eq!(shares.list().len(), 1);
        assert!(shares.add_to(&single.id, &[p(&["a.txt"])]).is_err());
        let (head, _) = ask(port, &format!("GET /s/{} HTTP/1.1\r\n\r\n", single.id));
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        let (head, _) = ask(port, &format!("HEAD /s/{id} HTTP/1.1\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

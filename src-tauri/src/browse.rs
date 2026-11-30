//! The folders of this computer, for the app's own folder picker
//! (src/FolderPicker.tsx), which stands in for the system's dialog so that
//! choosing a folder looks and works like the rest of the app.
//!
//! Only folders are told of, by name: nothing is opened or read. Hidden and
//! system folders are left out, as the system's own dialog leaves them out.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::Manager;

/// A place to start from: one of the user's own folders, or a drive.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    /// "home", "desktop", "documents", "downloads", "pictures", "videos",
    /// "music" or "drive": the interface names and marks it by this.
    pub kind: &'static str,
    /// A drive's own name ("C:"); the others are named by the interface.
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Folder {
    pub name: String,
    pub path: String,
}

/// One folder, opened: the way to it and the folders in it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Listing {
    pub path: String,
    pub name: String,
    /// The folder it lies in; none for a drive or the root.
    pub parent: Option<String>,
    /// The way down to it, from the drive or the root: each a step back.
    pub crumbs: Vec<Folder>,
    /// The folders in it, by name.
    pub folders: Vec<Folder>,
    /// How many files lie in it, said so an empty-looking folder is not
    /// taken for an empty one.
    pub files: usize,
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// What a folder is called: its own name, or for a drive or the root,
/// that ("C:", "/").
fn name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => {
            let whole = shown(path);
            let trimmed = whole.trim_end_matches(['\\', '/']);
            if trimmed.is_empty() { whole } else { trimmed.to_string() }
        }
    }
}

/// Whether a folder is one the system keeps out of sight.
fn hidden(entry: &std::fs::DirEntry) -> bool {
    if entry.file_name().to_string_lossy().starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Hidden, or the system's own.
        if entry.metadata().is_ok_and(|meta| meta.file_attributes() & 0x6 != 0) {
            return true;
        }
    }
    false
}

/// A path as typed or pasted: quotes around it are dropped.
fn typed(text: &str) -> &str {
    let text = text.trim();
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return text[1..text.len() - 1].trim();
        }
    }
    text
}

/// Opens a folder: the way to it and the folders it holds.
pub fn open(path: &Path) -> Result<Listing, String> {
    let entries = std::fs::read_dir(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("There is no folder at {}", path.display()),
        std::io::ErrorKind::PermissionDenied => format!("{} cannot be opened: access is denied", name_of(path)),
        _ => format!("{} cannot be opened: {e}", name_of(path)),
    })?;
    let mut folders = Vec::new();
    let mut files = 0;
    for entry in entries.flatten() {
        if hidden(&entry) {
            continue;
        }
        // A link to a folder counts as the folder it leads to.
        if entry.path().is_dir() {
            folders.push(Folder { name: entry.file_name().to_string_lossy().into_owned(), path: shown(&entry.path()) });
        } else {
            files += 1;
        }
    }
    folders.sort_by_cached_key(|folder| (folder.name.to_lowercase(), folder.name.clone()));
    let mut crumbs: Vec<Folder> = path.ancestors().map(|step| Folder { name: name_of(step), path: shown(step) }).collect();
    crumbs.reverse();
    Ok(Listing { path: shown(path), name: name_of(path), parent: path.parent().map(shown), crumbs, folders, files })
}

/// A name for a new folder: one name, with nothing in it a folder's name cannot have.
fn new_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the folder a name".into());
    }
    if name == "." || name == ".." || name.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()) {
        return Err("A folder's name cannot have any of these in it: < > : \" / \\ | ? *".into());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("A folder's name cannot end with a dot".into());
    }
    Ok(name)
}

/// Makes a folder inside another; the new folder's path.
pub fn make(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = new_name(name)?;
    let path = parent.join(name);
    if path.exists() {
        return Err(format!("There is already something named {name} here"));
    }
    std::fs::create_dir(&path).map_err(|e| format!("The folder could not be made: {e}"))?;
    Ok(path)
}

/* ---------- commands ---------- */

/// Where to start from: the user's own folders that exist, then the drives.
#[tauri::command]
pub fn browse_places(app: tauri::AppHandle) -> Vec<Place> {
    let at = app.path();
    let own = [
        ("desktop", at.desktop_dir()),
        ("downloads", at.download_dir()),
        ("documents", at.document_dir()),
        ("pictures", at.picture_dir()),
        ("videos", at.video_dir()),
        ("music", at.audio_dir()),
        ("home", at.home_dir()),
    ];
    let mut places: Vec<Place> = own
        .into_iter()
        .filter_map(|(kind, path)| {
            let path = path.ok().filter(|p| p.is_dir())?;
            Some(Place { kind, name: name_of(&path), path: shown(&path) })
        })
        .collect();
    #[cfg(windows)]
    for letter in 'C'..='Z' {
        let root = format!("{letter}:\\");
        if Path::new(&root).is_dir() {
            places.push(Place { kind: "drive", name: format!("{letter}:"), path: root });
        }
    }
    #[cfg(not(windows))]
    places.push(Place { kind: "drive", name: "/".into(), path: "/".into() });
    places
}

/// Opens a folder by its path; with none given, the user's own folder. Off
/// the main thread, as a folder on a slow drive takes a moment.
#[tauri::command(async)]
pub fn browse_folder(app: tauri::AppHandle, path: String) -> Result<Listing, String> {
    let path = typed(&path);
    if path.is_empty() {
        let home = app.path().home_dir().map_err(|e| e.to_string())?;
        return open(&home);
    }
    open(Path::new(path))
}

#[tauri::command]
pub fn make_folder(parent: String, name: String) -> Result<String, String> {
    make(Path::new(&parent), &name).map(|path| shown(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_opens_to_its_folders_and_the_way_to_it() {
        let base = std::env::temp_dir().join(format!("rushdownload-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("beta")).unwrap();
        std::fs::create_dir_all(base.join("Alpha")).unwrap();
        std::fs::create_dir_all(base.join(".hidden")).unwrap();
        std::fs::write(base.join("a.txt"), b"a").unwrap();
        std::fs::write(base.join("b.txt"), b"b").unwrap();

        let listing = open(&base).unwrap();
        assert_eq!(listing.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Alpha", "beta"]);
        assert_eq!(listing.folders[0].path, shown(&base.join("Alpha")));
        assert_eq!(listing.files, 2);
        assert_eq!(listing.name, name_of(&base));
        assert_eq!(listing.parent, base.parent().map(shown));
        // The way to it: from the drive or the root down to the folder itself.
        assert_eq!(listing.crumbs.last().unwrap().path, shown(&base));
        assert!(listing.crumbs.len() >= 2 && !listing.crumbs[0].name.is_empty());
        assert_eq!(open(Path::new(&listing.crumbs[0].path)).unwrap().parent, None);

        // A new folder is made with a proper name only, and not over another.
        let made = make(&base, "  New one ").unwrap();
        assert!(made.is_dir() && made == base.join("New one"));
        assert!(make(&base, "New one").unwrap_err().contains("already"));
        for bad in ["", "  ", "..", "a/b", "a\\b", "what?", "trailing."] {
            assert!(make(&base, bad).is_err(), "{bad}");
        }
        assert!(open(&base.join("missing")).unwrap_err().contains("no folder"));
        assert!(open(&base.join("a.txt")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_pasted_path_loses_its_quotes() {
        assert_eq!(typed("  \"C:\\Users\\me\\My Files\"  "), "C:\\Users\\me\\My Files");
        assert_eq!(typed("/home/me"), "/home/me");
    }
}

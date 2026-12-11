//! The editor's projects (the engine's edit.rs): files are added to a
//! project, and a project is rendered into one video in the downloads
//! folder, its progress sent to the window as it goes. Projects are saved
//! by name in the app's own folder, and a link's subtitles are fetched to
//! lay over an edit as captions.

use std::path::PathBuf;
use std::sync::Mutex;

use rushdownload_engine::{Caption, EditMedia, EditProject, SavedEdit};
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::AppState;

/// The files this run of the app has rendered: the window may open or
/// show these, and no other path, by naming them.
static RENDERED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn rendered(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if !RENDERED.lock().unwrap().contains(&path) {
        return Err("That is not a video the editor made".into());
    }
    if !path.is_file() {
        return Err("That video is no longer there".into());
    }
    Ok(path)
}

/// A video or picture the user picked, as a project shows it; it can be
/// played in the editor from now on.
#[tauri::command]
pub async fn edit_media(state: State<'_, AppState>, path: String) -> Result<EditMedia, String> {
    let engine = state.0.clone();
    engine.edit_media(&path).await
}

/// Keeps a voice-over recorded in the editor, sent as the recording's bytes,
/// in the app's own folder; resolves with the sound file to put under the video.
#[tauri::command]
pub async fn save_voice(app: AppHandle, state: State<'_, AppState>, request: Request<'_>) -> Result<EditMedia, String> {
    let InvokeBody::Raw(recorded) = request.body() else {
        return Err("The recording did not arrive".into());
    };
    let recorded = recorded.clone();
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?.join("Voice-overs");
    let engine = state.0.clone();
    engine.save_voice(&recorded, &dir).await
}

/// Renders a project; "edit-progress" tells the window how far along it is,
/// from 0 to 1. Resolves with the finished file's path.
#[tauri::command]
pub async fn render_edit(app: AppHandle, state: State<'_, AppState>, project: EditProject) -> Result<String, String> {
    let engine = state.0.clone();
    let tell = app.clone();
    // FFmpeg tells its place many times a second; the window is told at most every 1%.
    let last = Mutex::new(-1.0f64);
    let out = engine
        .render_edit(project, move |at| {
            let mut shown = last.lock().unwrap();
            if at >= 1.0 || at - *shown >= 0.01 || at == 0.0 {
                *shown = at;
                let _ = tell.emit("edit-progress", at);
            }
        })
        .await?;
    RENDERED.lock().unwrap().push(out.clone());
    Ok(out.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn cancel_render(state: State<AppState>) {
    state.0.cancel_render();
}

/// Plays a rendered video in the system's player.
#[tauri::command]
pub fn open_render(app: AppHandle, path: String) -> Result<(), String> {
    let path = rendered(&path)?;
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

/// Shows a rendered video in its folder.
#[tauri::command]
pub fn reveal_render(app: AppHandle, path: String) -> Result<(), String> {
    let path = rendered(&path)?;
    app.opener().reveal_item_in_dir(&path).map_err(|e| e.to_string())
}

/// A video page's subtitles, timed in the video.
#[tauri::command]
pub async fn edit_captions(state: State<'_, AppState>, url: String) -> Result<Vec<Caption>, String> {
    let engine = state.0.clone();
    engine.edit_captions(&url).await
}

/// Where projects are saved: the app's own folder, not the downloads.
fn projects(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("Projects"))
}

/// Saves the editor's project under a name, over one saved under it before.
#[tauri::command]
pub fn save_edit(app: AppHandle, state: State<AppState>, name: String, doc: serde_json::Value) -> Result<SavedEdit, String> {
    state.0.save_edit(&projects(&app)?, &name, &doc)
}

#[tauri::command]
pub fn saved_edits(app: AppHandle, state: State<AppState>) -> Result<Vec<SavedEdit>, String> {
    Ok(state.0.saved_edits(&projects(&app)?))
}

#[tauri::command]
pub fn open_edit(app: AppHandle, state: State<AppState>, name: String) -> Result<serde_json::Value, String> {
    state.0.open_edit(&projects(&app)?, &name)
}

#[tauri::command]
pub fn delete_edit(app: AppHandle, state: State<AppState>, name: String) -> Result<(), String> {
    state.0.delete_edit(&projects(&app)?, &name)
}

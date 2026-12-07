use std::cmp::Ordering;
use std::fs::metadata;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use tauri::{async_runtime, AppHandle, Manager, State};

use crate::app::{action, RecordingManager};
use crate::postprocess;
use crate::recorder::MetadataFile;
use crate::state::{MarkerFlags, Settings, SettingsFile, SettingsWrapper};
use crate::util::compare_time;

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn get_marker_flags(settings: State<SettingsWrapper>) -> MarkerFlags {
    settings.get_marker_flags()
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn set_marker_flags(
    marker_flags: MarkerFlags,
    settings: State<SettingsWrapper>,
    settings_file: State<SettingsFile>,
) {
    settings.set_marker_flags(marker_flags);
    settings.write_to_file(settings_file.get());
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn get_recordings_path(settings: State<SettingsWrapper>) -> PathBuf {
    settings.get_recordings_path().to_path_buf()
}

fn video_path(root: &Path, video_id: &str) -> Option<PathBuf> {
    let relative = Path::new(video_id);
    let parts: Vec<_> = relative.components().collect();
    let valid = match parts.as_slice() {
        [Component::Normal(_)] => true,
        [Component::Normal(folder), Component::Normal(_)] => {
            *folder == postprocess::HIGHLIGHTS_FOLDER || *folder == postprocess::CLIPS_FOLDER
        }
        _ => false,
    };
    if !valid {
        log::warn!("refused video id {video_id}");
        return None;
    }
    Some(root.join(relative))
}

fn resolve(app_handle: &AppHandle, video_id: &str) -> Option<PathBuf> {
    video_path(&app_handle.state::<SettingsWrapper>().get_recordings_path(), video_id)
}

fn derived_videos(root: &Path, folder: &str) -> Vec<PathBuf> {
    let Ok(read_dir) = root.join(folder).read_dir() else {
        return vec![];
    };
    read_dir
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "mp4"))
        .collect()
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn get_recordings_size(app_handle: AppHandle) -> f32 {
    let root = app_handle.state::<SettingsWrapper>().get_recordings_path().to_path_buf();
    let mut size = 0;
    let files = app_handle
        .get_recordings()
        .into_iter()
        .chain(derived_videos(&root, postprocess::HIGHLIGHTS_FOLDER))
        .chain(derived_videos(&root, postprocess::CLIPS_FOLDER));
    for file in files {
        if let Ok(metadata) = metadata(file) {
            size += metadata.len();
        }
    }
    size as f32 / 1_000_000_000.0
}

#[cfg_attr(test, derive(specta::Type))]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    video_id: String,
    metadata: Option<MetadataFile>,
    has_highlight: bool,
    recorded_at: u64,
    kind: String,
    source_video_id: Option<String>,
    highlight_video_id: Option<String>,
}

fn match_key(metadata: &Option<MetadataFile>) -> Option<String> {
    match metadata {
        Some(MetadataFile::Metadata(game)) => Some(game.match_id.to_string()),
        _ => None,
    }
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn get_recordings_list(app_handle: AppHandle) -> Vec<Recording> {
    let mut recordings = app_handle.get_recordings();
    // sort by time created (index 0 is newest)
    recordings.sort_by(|a, b| compare_time(a, b).unwrap_or(Ordering::Equal));
    let mut ret = Vec::new();
    for path in recordings {
        if let Some(video_id) = path
            .file_name()
            .and_then(|fname| fname.to_os_string().into_string().ok())
        {
            let metadata = action::get_recording_metadata(&path, true).ok();
            let has_highlight = postprocess::highlight_path(&path).is_file();
            let recorded_at = metadata_time_ms(&path);
            ret.push(Recording {
                video_id,
                metadata,
                has_highlight,
                recorded_at,
                kind: String::from("game"),
                source_video_id: None,
                highlight_video_id: None,
            });
        }
    }

    let root = app_handle.state::<SettingsWrapper>().get_recordings_path().to_path_buf();
    for (folder, kind) in [(postprocess::HIGHLIGHTS_FOLDER, "highlight"), (postprocess::CLIPS_FOLDER, "clip")] {
        for path in derived_videos(&root, folder) {
            let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else {
                continue;
            };
            if kind == "highlight" {
                postprocess::ensure_highlight_metadata(&path, &root);
            }
            ret.push(Recording {
                video_id: format!("{folder}/{name}"),
                metadata: action::get_recording_metadata(&path, false).ok(),
                has_highlight: false,
                recorded_at: metadata_time_ms(&path),
                kind: String::from(kind),
                source_video_id: None,
                highlight_video_id: None,
            });
        }
    }

    let games: std::collections::HashMap<String, String> = ret
        .iter()
        .filter(|recording| recording.kind == "game")
        .filter_map(|recording| Some((match_key(&recording.metadata)?, recording.video_id.clone())))
        .collect();
    let highlights: std::collections::HashMap<String, String> = ret
        .iter()
        .filter(|recording| recording.kind == "highlight")
        .filter_map(|recording| Some((match_key(&recording.metadata)?, recording.video_id.clone())))
        .collect();
    for recording in &mut ret {
        let Some(key) = match_key(&recording.metadata) else { continue };
        match recording.kind.as_str() {
            "game" => {
                recording.highlight_video_id = highlights.get(&key).cloned();
                recording.has_highlight = recording.highlight_video_id.is_some();
            }
            "highlight" => recording.source_video_id = games.get(&key).cloned(),
            _ => {}
        }
    }
    ret
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn open_recordings_folder(state: State<SettingsWrapper>) {
    if let Err(e) = state
        .get_recordings_path()
        .canonicalize()
        .and_then(|path| Command::new("explorer").arg(path).spawn())
    {
        log::error!("failed to open recordings-folder: {e:?}");
    }
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn rename_video(video_id: String, new_video_id: String, state: State<SettingsWrapper>) -> bool {
    let Some(recording) = video_path(&state.get_recordings_path(), &video_id) else {
        return false;
    };
    action::rename_recording(recording, new_video_id).unwrap_or_else(|e| {
        log::error!("failed to rename video: {e}");
        false
    })
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn delete_video(video_id: String, state: State<SettingsWrapper>) -> bool {
    let Some(recording) = video_path(&state.get_recordings_path(), &video_id) else {
        return false;
    };

    match action::delete_recording(recording) {
        Ok(_) => true,
        Err(e) => {
            log::error!("failed to delete video: {e}");
            false
        }
    }
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn get_metadata(video_id: String, state: State<SettingsWrapper>) -> Option<MetadataFile> {
    let path = video_path(&state.get_recordings_path(), &video_id)?;
    action::get_recording_metadata(&path, true).ok()
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn toggle_favorite(video_id: String, state: State<SettingsWrapper>) -> Option<bool> {
    let path = video_path(&state.get_recordings_path(), &video_id)?;

    let mut metadata = action::get_recording_metadata(&path, true).ok()?;
    let favorite = !metadata.is_favorite();
    metadata.set_favorite(favorite);
    action::save_recording_metadata(&path, &metadata).ok()?;

    Some(favorite)
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn confirm_delete(settings: State<SettingsWrapper>) -> bool {
    settings.confirm_delete()
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn disable_confirm_delete(settings: State<SettingsWrapper>, settings_file: State<SettingsFile>) {
    settings.set_confirm_delete(false);
    settings.write_to_file(settings_file.get());
}

fn metadata_time_ms(path: &std::path::Path) -> u64 {
    metadata(path)
        .and_then(|m| m.created().or_else(|_| m.modified()))
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_millis() as u64)
}

#[tauri::command]
pub fn is_recording(app_handle: AppHandle) -> bool {
    app_handle.state::<crate::state::CurrentlyRecording>().get().is_some()
}

#[tauri::command]
pub fn get_settings(settings: State<SettingsWrapper>) -> Settings {
    settings.snapshot()
}

#[tauri::command]
pub fn set_settings(new_settings: Settings, settings: State<SettingsWrapper>, app_handle: AppHandle) {
    settings.update(&app_handle, new_settings);
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackFile {
    name: String,
    path: PathBuf,
}

#[tauri::command]
pub async fn get_audio_tracks(video_id: String, app_handle: AppHandle) -> Vec<AudioTrackFile> {
    let Some(video) = resolve(&app_handle, &video_id) else {
        return vec![];
    };
    let Ok(metadata) = action::get_recording_metadata(&video, false) else {
        return vec![];
    };
    let names = postprocess::audio_track_names(&metadata);
    if names.is_empty() {
        return vec![];
    }

    let result = async_runtime::spawn_blocking({
        let app_handle = app_handle.clone();
        let count = names.len();
        move || postprocess::extract_audio_tracks(&app_handle, &video, count)
    })
    .await;

    match result {
        Ok(Ok(paths)) => names
            .into_iter()
            .zip(paths)
            .map(|(name, path)| AudioTrackFile { name, path })
            .collect(),
        Ok(Err(e)) => {
            log::error!("failed to extract audio tracks: {e}");
            vec![]
        }
        Err(e) => {
            log::error!("audio track task failed: {e}");
            vec![]
        }
    }
}

#[tauri::command]
pub fn get_highlight(video_id: String, settings: State<SettingsWrapper>) -> Option<PathBuf> {
    let path = postprocess::highlight_path(&video_path(&settings.get_recordings_path(), &video_id)?);
    path.is_file().then_some(path)
}

#[tauri::command]
pub async fn create_highlight(video_id: String, app_handle: AppHandle) -> Result<Option<PathBuf>, String> {
    let Some(video) = resolve(&app_handle, &video_id) else {
        return Err(String::from("この動画からはハイライトを作れません"));
    };
    let Ok(MetadataFile::Metadata(metadata)) = action::get_recording_metadata(&video, false) else {
        return Err(String::from("この試合のデータがまだありません"));
    };
    let options = app_handle.state::<SettingsWrapper>().highlight_options();

    async_runtime::spawn_blocking(move || postprocess::create_highlight(&app_handle, &video, &metadata, &options))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| {
            log::error!("failed to create highlight: {e}");
            String::from("ハイライトを作れませんでした")
        })
}

#[tauri::command]
pub async fn check_black_video(video_id: String, app_handle: AppHandle) -> bool {
    let Some(video) = resolve(&app_handle, &video_id) else {
        return false;
    };
    async_runtime::spawn_blocking(move || postprocess::looks_black(&app_handle, &video).unwrap_or(false))
        .await
        .unwrap_or(false)
}

#[tauri::command]
pub fn show_in_folder(path: PathBuf, settings: State<SettingsWrapper>) {
    let inside_recordings = match (path.canonicalize(), settings.get_recordings_path().canonicalize()) {
        (Ok(path), Ok(root)) => path.starts_with(root),
        _ => false,
    };
    if !inside_recordings {
        log::warn!("refused to open path outside the recordings folder: {}", path.display());
        return;
    }
    let path: PathBuf = path.components().collect();
    let result = if path.is_file() {
        Command::new("explorer").arg(format!("/select,{}", path.display())).spawn()
    } else {
        Command::new("explorer").arg(&path).spawn()
    };
    if let Err(e) = result {
        log::error!("failed to open explorer: {e:?}");
    }
}

#[tauri::command]
pub async fn export_video(
    video_id: String,
    start: Option<f64>,
    end: Option<f64>,
    muted: Vec<usize>,
    app_handle: AppHandle,
) -> Result<String, String> {
    let Some(video) = resolve(&app_handle, &video_id) else {
        return Err(String::from("この動画は保存し直せません"));
    };
    let range = match (start, end) {
        (Some(start), Some(end)) => {
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end - start < 0.5 {
                return Err(String::from("クリップの範囲を確かめてください"));
            }
            Some((start, end))
        }
        _ => None,
    };

    let output = async_runtime::spawn_blocking(move || postprocess::export_video(&app_handle, &video, range, &muted))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| {
            log::error!("failed to export video: {e}");
            String::from("動画を保存できませんでした")
        })?;

    let name = output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| String::from("動画を保存できませんでした"))?;
    Ok(format!("{}/{name}", postprocess::CLIPS_FOLDER))
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbnailInfo {
    path: PathBuf,
    duration: f64,
}

#[tauri::command]
pub async fn get_thumbnail(video_id: String, app_handle: AppHandle) -> Option<ThumbnailInfo> {
    let video = resolve(&app_handle, &video_id)?;
    async_runtime::spawn_blocking(move || postprocess::thumbnail(&app_handle, &video))
        .await
        .ok()?
        .map_err(|e| log::warn!("failed to create thumbnail: {e}"))
        .ok()
        .map(|thumbnail| ThumbnailInfo {
            path: thumbnail.path,
            duration: thumbnail.duration,
        })
}

#[cfg(test)]
mod path_tests {
    use std::path::Path;

    use super::video_path;

    #[test]
    fn accepts_recordings_highlights_and_clips() {
        let root = Path::new("videos");
        assert_eq!(video_path(root, "game.mp4"), Some(root.join("game.mp4")));
        assert_eq!(video_path(root, "highlights/game.mp4"), Some(root.join("highlights/game.mp4")));
        assert_eq!(video_path(root, "clips/game.mp4"), Some(root.join("clips/game.mp4")));
    }

    #[test]
    fn rejects_other_locations() {
        let root = Path::new("videos");
        assert_eq!(video_path(root, "../game.mp4"), None);
        assert_eq!(video_path(root, "other/game.mp4"), None);
        assert_eq!(video_path(root, "/game.mp4"), None);
        assert_eq!(video_path(root, "clips/a/game.mp4"), None);
        assert_eq!(video_path(root, ""), None);
    }
}

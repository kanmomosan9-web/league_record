use std::cmp::Ordering;
use std::fs::metadata;
use std::path::PathBuf;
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

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn get_recordings_size(app_handle: AppHandle) -> f32 {
    let mut size = 0;
    for file in app_handle.get_recordings() {
        if let Ok(metadata) = metadata(file) {
            size += metadata.len();
        }
    }
    size as f32 / 1_000_000_000.0 // in Gigabyte
}

#[cfg_attr(test, derive(specta::Type))]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    video_id: String,
    metadata: Option<MetadataFile>,
    has_highlight: bool,
    recorded_at: u64,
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
            });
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
    let recording = state.get_recordings_path().join(video_id);
    action::rename_recording(recording, new_video_id).unwrap_or_else(|e| {
        log::error!("failed to rename video: {e}");
        false
    })
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn delete_video(video_id: String, state: State<SettingsWrapper>) -> bool {
    let recording = state.get_recordings_path().join(video_id);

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
    let path = state.get_recordings_path().join(video_id);
    action::get_recording_metadata(&path, true).ok()
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn toggle_favorite(video_id: String, state: State<SettingsWrapper>) -> Option<bool> {
    let path = state.get_recordings_path().join(video_id);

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
    let video = app_handle.state::<SettingsWrapper>().get_recordings_path().join(video_id);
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
    let path = postprocess::highlight_path(&settings.get_recordings_path().join(video_id));
    path.is_file().then_some(path)
}

#[tauri::command]
pub async fn create_highlight(video_id: String, app_handle: AppHandle) -> Result<Option<PathBuf>, String> {
    let video = app_handle.state::<SettingsWrapper>().get_recordings_path().join(video_id);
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
    let video = app_handle.state::<SettingsWrapper>().get_recordings_path().join(video_id);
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
    let result = if path.is_file() {
        Command::new("explorer").arg(format!("/select,{}", path.display())).spawn()
    } else {
        Command::new("explorer").arg(&path).spawn()
    };
    if let Err(e) = result {
        log::error!("failed to open explorer: {e:?}");
    }
}

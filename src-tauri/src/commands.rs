use std::cmp::Ordering;
use std::fs::metadata;
use std::path::{Component, Path, PathBuf};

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
            *folder == postprocess::HIGHLIGHTS_FOLDER
                || *folder == postprocess::CLIPS_FOLDER
                || *folder == postprocess::DISCORD_FOLDER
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
        .chain(derived_videos(&root, postprocess::CLIPS_FOLDER))
        .chain(derived_videos(&root, postprocess::DISCORD_FOLDER));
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
    size: u64,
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
    let mut deferred = Vec::new();
    for path in recordings {
        if let Some(video_id) = path
            .file_name()
            .and_then(|fname| fname.to_os_string().into_string().ok())
        {
            let metadata = action::get_recording_metadata(&path, false).ok();
            if matches!(metadata, Some(MetadataFile::Deferred(_))) && finished_long_ago(&path) {
                deferred.push(path.clone());
            }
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
                size: std::fs::metadata(&path).map_or(0, |m| m.len()),
            });
        }
    }

    let root = app_handle.state::<SettingsWrapper>().get_recordings_path().to_path_buf();
    for (folder, kind) in [
        (postprocess::HIGHLIGHTS_FOLDER, "highlight"),
        (postprocess::CLIPS_FOLDER, "clip"),
        (postprocess::DISCORD_FOLDER, "discord"),
    ] {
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
                size: std::fs::metadata(&path).map_or(0, |m| m.len()),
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
    fetch_deferred_in_background(app_handle, deferred);
    ret
}

fn finished_long_ago(video: &Path) -> bool {
    metadata(video.with_extension("json"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|elapsed| elapsed.as_secs() > 600)
}

static FETCHING_DEFERRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn fetch_deferred_in_background(app_handle: AppHandle, videos: Vec<PathBuf>) {
    use std::sync::atomic::Ordering;
    if videos.is_empty() || FETCHING_DEFERRED.swap(true, Ordering::SeqCst) {
        return;
    }
    if app_handle.state::<crate::state::CurrentlyRecording>().get().is_some() {
        FETCHING_DEFERRED.store(false, Ordering::SeqCst);
        return;
    }
    std::thread::spawn(move || {
        let mut changed = Vec::new();
        for video in videos {
            if let Ok(MetadataFile::Metadata(_)) = action::get_recording_metadata(&video, true) {
                if let Some(name) = video.file_name() {
                    changed.push(name.to_string_lossy().into_owned());
                }
            }
        }
        FETCHING_DEFERRED.store(false, Ordering::SeqCst);
        if !changed.is_empty() {
            use crate::app::{AppEvent, EventManager};
            if let Err(e) = app_handle.send_event(AppEvent::MetadataChanged { payload: changed }) {
                log::warn!("failed to send event: {e}");
            }
        }
    });
}

#[cfg_attr(test, specta::specta)]
#[tauri::command]
pub fn open_recordings_folder(state: State<SettingsWrapper>) {
    crate::reveal::open_folder(&state.get_recordings_path());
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
    let root = state.get_recordings_path();
    let Some(recording) = video_path(&root, &video_id) else {
        return false;
    };

    match crate::trash::move_to_trash(&root, &video_id, &recording) {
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
    if path.is_file() {
        crate::reveal::reveal(&path);
    } else {
        crate::reveal::open_folder(&path);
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

#[tauri::command]
pub fn get_recording_status() -> crate::status_overlay::RecordingStatus {
    crate::status_overlay::status()
}

#[tauri::command]
pub fn get_capture_targets() -> crate::manual::Targets {
    crate::manual::targets()
}

#[tauri::command]
pub fn get_tft_status() -> crate::tft::TftStatus {
    crate::tft::status()
}

#[tauri::command]
pub fn overlay_release_focus() {
    crate::status_overlay::restore_focus();
}

async fn stop_any(app_handle: &AppHandle) {
    if crate::manual::is_active() {
        let app = app_handle.clone();
        _ = async_runtime::spawn_blocking(move || crate::manual::stop(&app)).await;
        return;
    }
    crate::recorder::STOP_GAME_RECORDING.notify_waiters();
    for _ in 0..40 {
        if app_handle.state::<crate::state::CurrentlyRecording>().get().is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

#[tauri::command]
pub async fn start_recording(target: Option<crate::manual::Target>, app_handle: AppHandle) -> Result<(), String> {
    let target = target.unwrap_or_else(crate::manual::default_target);
    async_runtime::spawn_blocking(move || crate::manual::start(&app_handle, target))
        .await
        .map_err(|e| e.to_string())?
        .map(|_| ())
        .map_err(|e| {
            log::error!("failed to start manual recording: {e}");
            match e.to_string().as_str() {
                "already recording" => String::from("すでに録画中です"),
                "League of Legends is not running" => String::from("LoLの試合画面が見つかりません"),
                "window is closed or minimized" | "window is closed" => {
                    String::from("ウィンドウが閉じているか最小化されています")
                }
                _ => String::from("録画を始められませんでした"),
            }
        })
}

#[tauri::command]
pub async fn stop_recording(app_handle: AppHandle) {
    stop_any(&app_handle).await;
}

#[tauri::command]
pub async fn toggle_recording(app_handle: AppHandle) -> Result<crate::status_overlay::RecordingStatus, String> {
    if crate::status_overlay::status().recording {
        stop_any(&app_handle).await;
    } else {
        start_recording(None, app_handle).await?;
    }
    Ok(crate::status_overlay::status())
}

#[tauri::command]
pub fn get_trash(settings: State<SettingsWrapper>) -> Vec<crate::trash::TrashItem> {
    let root = settings.get_recordings_path();
    crate::trash::purge_expired(&root, settings.trash_days());
    crate::trash::list(&root, settings.trash_days())
}

#[tauri::command]
pub fn restore_from_trash(id: String, settings: State<SettingsWrapper>) -> Result<String, String> {
    crate::trash::restore(&settings.get_recordings_path(), &id).map_err(|e| {
        log::error!("failed to restore {id}: {e}");
        String::from("元に戻せませんでした")
    })
}

#[tauri::command]
pub fn delete_from_trash(id: String, settings: State<SettingsWrapper>) -> bool {
    crate::trash::delete(&settings.get_recordings_path(), &id)
        .map_err(|e| log::error!("failed to delete {id}: {e}"))
        .is_ok()
}

#[tauri::command]
pub fn empty_trash(settings: State<SettingsWrapper>) -> bool {
    crate::trash::empty(&settings.get_recordings_path())
        .map_err(|e| log::error!("failed to empty trash: {e}"))
        .is_ok()
}

#[tauri::command]
pub async fn compress_for_discord(video_id: String, muted: Vec<usize>, app_handle: AppHandle) -> Result<String, String> {
    let Some(video) = resolve(&app_handle, &video_id) else {
        return Err(String::from("この動画は圧縮できません"));
    };
    let output = async_runtime::spawn_blocking(move || {
        let last = std::sync::Mutex::new((u32::MAX, -1i32));
        let report = |ratio: f64, attempt: u32| {
            let percent = (ratio * 100.0).floor() as i32;
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if *last == (attempt, percent) {
                return;
            }
            *last = (attempt, percent);
            let payload = serde_json::json!({ "videoId": video_id, "percent": percent, "attempt": attempt });
            _ = tauri::Emitter::emit(&app_handle, "discord-progress", payload);
        };
        postprocess::compress_for_discord(&app_handle, &video, &muted, &report)
    })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| match e {
            postprocess::DiscordError::TooLong => String::from(
                "動画が長すぎて、見られる画質のまま20MBに収められません。必要な場面をクリップにしてから圧縮してください",
            ),
            postprocess::DiscordError::Failed(e) => {
                log::error!("failed to compress for discord: {e}");
                String::from("圧縮できませんでした")
            }
        })?;
    let name = output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| String::from("圧縮できませんでした"))?;
    Ok(format!("{}/{name}", postprocess::DISCORD_FOLDER))
}

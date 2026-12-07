use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager};

use crate::app::{action, AppEvent, EventManager};
use crate::recorder::{Event, GameMetadata, MetadataFile};
use crate::state::{HighlightOptions, SettingsWrapper};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
const TRACKS_FOLDER: &str = ".tracks";
pub const HIGHLIGHTS_FOLDER: &str = "highlights";
pub const CLIPS_FOLDER: &str = "clips";
const KEYFRAME_INTERVAL_SECS: f64 = 2.0;

static FFMPEG_LOCK: Mutex<()> = Mutex::new(());

fn stem(video: &Path) -> String {
    video
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn tracks_dir(video: &Path) -> PathBuf {
    video.with_file_name(TRACKS_FOLDER).join(stem(video))
}

pub fn track_file(video: &Path, index: usize) -> PathBuf {
    tracks_dir(video).join(format!("{index}.m4a"))
}

pub fn highlight_path(video: &Path) -> PathBuf {
    video
        .with_file_name(HIGHLIGHTS_FOLDER)
        .join(format!("{}.mp4", stem(video)))
}

pub fn rename_sidecars(video: &Path, new_video: &Path) {
    let from = tracks_dir(video);
    if from.exists() {
        if let Err(e) = fs::rename(&from, tracks_dir(new_video)) {
            log::warn!("failed to rename {}: {e}", from.display());
        }
    }
}

pub fn delete_sidecars(video: &Path) {
    let tracks = tracks_dir(video);
    if tracks.is_dir() {
        if let Err(e) = fs::remove_dir_all(&tracks) {
            log::warn!("failed to delete {}: {e}", tracks.display());
        }
    }
}

fn ffmpeg(app_handle: &AppHandle) -> Result<Command> {
    let path = app_handle.path().resolve("ffmpeg.exe", BaseDirectory::Resource)?;
    if !path.is_file() {
        bail!("ffmpeg not found at {}", path.display());
    }
    let mut command = Command::new(path);
    command
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .args(["-hide_banner", "-loglevel", "error", "-y"]);
    Ok(command)
}

fn run(mut command: Command) -> Result<()> {
    let output = command.output().context("failed to start ffmpeg")?;
    if !output.status.success() {
        bail!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

pub fn audio_track_names(metadata: &MetadataFile) -> Vec<String> {
    match metadata {
        MetadataFile::Metadata(metadata) => metadata.audio_tracks.clone(),
        MetadataFile::Deferred(deferred) => deferred.audio_tracks.clone(),
        MetadataFile::NoData(_) => vec![],
    }
}

pub fn extract_audio_tracks(app_handle: &AppHandle, video: &Path, count: usize) -> Result<Vec<PathBuf>> {
    let files: Vec<PathBuf> = (1..=count).map(|index| track_file(video, index)).collect();
    if files.iter().all(|file| file.is_file()) {
        return Ok(files);
    }

    let _guard = FFMPEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if files.iter().all(|file| file.is_file()) {
        return Ok(files);
    }

    let dir = tracks_dir(video);
    fs::create_dir_all(&dir)?;
    let mut command = ffmpeg(app_handle)?;
    command.arg("-i").arg(video);
    for (index, file) in files.iter().enumerate() {
        command
            .args(["-map", &format!("0:a:{}", index + 1), "-vn", "-c", "copy"])
            .arg(file);
    }
    if let Err(e) = run(command) {
        _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(files)
}

pub fn looks_black(app_handle: &AppHandle, video: &Path) -> Result<bool> {
    let mut command = ffmpeg(app_handle)?;
    command
        .args(["-loglevel", "info", "-ss", "5", "-t", "30", "-i"])
        .arg(video)
        .args(["-an", "-vf", "blackdetect=d=0.5:pix_th=0.05", "-f", "null", "-"]);
    let output = command.output().context("failed to start ffmpeg")?;
    let log = String::from_utf8_lossy(&output.stderr);
    let black: f64 = log
        .lines()
        .filter_map(|line| line.split("black_duration:").nth(1))
        .filter_map(|value| value.trim().split_whitespace().next()?.parse::<f64>().ok())
        .sum();
    Ok(black >= 20.0)
}

pub fn highlight_times(metadata: &GameMetadata, options: &HighlightOptions) -> Vec<f64> {
    let participant = metadata.participant_id;
    let offset = metadata.ingame_time_rec_start_offset;

    let mut times: Vec<f64> = metadata
        .events
        .iter()
        .filter(|game_event| match &game_event.event {
            Event::ChampionKill {
                killer_id,
                victim_id,
                assisting_participant_ids,
                ..
            } => {
                (options.kills && *killer_id == participant)
                    || (options.assists && assisting_participant_ids.contains(&participant))
                    || (options.deaths && *victim_id == participant)
            }
            Event::EliteMonsterKill {
                killer_id,
                assisting_participant_ids,
                ..
            } => options.objectives && (*killer_id == participant || assisting_participant_ids.contains(&participant)),
            Event::BuildingKill { .. } => false,
        })
        .map(|game_event| game_event.timestamp as f64 / 1000.0 - offset)
        .chain(metadata.highlights.iter().map(|ms| ms / 1000.0 - offset))
        .filter(|time| *time >= 0.0)
        .collect();
    times.sort_by(f64::total_cmp);
    times
}

fn keyframe_before(time: f64) -> f64 {
    (time.max(0.0) / KEYFRAME_INTERVAL_SECS).floor() * KEYFRAME_INTERVAL_SECS
}

fn segments(times: &[f64], before: f64, after: f64) -> Vec<(f64, f64)> {
    let mut segments: Vec<(f64, f64)> = Vec::new();
    for time in times {
        let start = keyframe_before(time - before);
        let end = time + after;
        match segments.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => segments.push((start, end)),
        }
    }
    segments
}

fn remap(time: f64, segments: &[(f64, f64)]) -> Option<f64> {
    let mut offset = 0.0;
    for (start, end) in segments {
        if time >= *start && time <= *end {
            return Some(offset + time - start);
        }
        offset += end - start;
    }
    None
}

pub fn derived_metadata(metadata: &GameMetadata, segments: &[(f64, f64)]) -> GameMetadata {
    let offset = metadata.ingame_time_rec_start_offset;
    let mut derived = metadata.clone();
    derived.favorite = false;
    derived.ingame_time_rec_start_offset = 0.0;
    derived.events = metadata
        .events
        .iter()
        .filter_map(|game_event| {
            let time = remap(game_event.timestamp as f64 / 1000.0 - offset, segments)?;
            let mut game_event = game_event.clone();
            game_event.timestamp = (time * 1000.0).round() as i64;
            Some(game_event)
        })
        .collect();
    derived.highlights = metadata
        .highlights
        .iter()
        .filter_map(|ms| remap(ms / 1000.0 - offset, segments).map(|time| time * 1000.0))
        .collect();
    derived
}

fn save_derived_metadata(source: &Path, output: &Path, segments: &[(f64, f64)]) {
    let metadata = match action::get_recording_metadata(source, false) {
        Ok(MetadataFile::Metadata(metadata)) => MetadataFile::Metadata(derived_metadata(&metadata, segments)),
        _ => MetadataFile::NoData(crate::recorder::NoData { favorite: false }),
    };
    if let Err(e) = action::save_recording_metadata(output, &metadata) {
        log::error!("failed to save metadata for {}: {e}", output.display());
    }
}

pub fn ensure_highlight_metadata(highlight: &Path, recordings: &Path) {
    if highlight.with_extension("json").is_file() {
        return;
    }
    let source = recordings.join(format!("{}.mp4", stem(highlight)));
    if let Ok(MetadataFile::Metadata(metadata)) = action::get_recording_metadata(&source, false) {
        let metadata = MetadataFile::Metadata(derived_metadata(&metadata, &[]));
        if let Err(e) = action::save_recording_metadata(highlight, &metadata) {
            log::warn!("failed to save highlight metadata: {e}");
        }
    }
}

fn unique_clip_path(video: &Path, start: f64, end: f64) -> PathBuf {
    let label = |secs: f64| {
        let secs = secs.max(0.0).round() as u64;
        format!("{}m{:02}s", secs / 60, secs % 60)
    };
    let folder = video
        .parent()
        .map(|parent| {
            if parent.file_name().is_some_and(|name| name == HIGHLIGHTS_FOLDER || name == CLIPS_FOLDER) {
                parent.with_file_name(CLIPS_FOLDER)
            } else {
                parent.join(CLIPS_FOLDER)
            }
        })
        .unwrap_or_else(|| PathBuf::from(CLIPS_FOLDER));
    let base = format!("{}_{}-{}", stem(video), label(start), label(end));
    let mut candidate = folder.join(format!("{base}.mp4"));
    let mut number = 2;
    while candidate.exists() {
        candidate = folder.join(format!("{base}_{number}.mp4"));
        number += 1;
    }
    candidate
}

pub fn create_clip(app_handle: &AppHandle, video: &Path, start: f64, end: f64) -> Result<PathBuf> {
    let _guard = FFMPEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let output = unique_clip_path(video, start, end);
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder)?;
    }

    let mut command = ffmpeg(app_handle)?;
    command
        .args(["-ss", &format!("{start:.3}")])
        .arg("-i")
        .arg(video)
        .args(["-t", &format!("{:.3}", end - start)])
        .args(["-map", "0", "-c:v", "h264_nvenc", "-preset", "p5", "-rc", "constqp", "-qp", "20"])
        .args(["-c:a", "copy", "-movflags", "+faststart"])
        .arg(&output);
    let segment = match run(command) {
        Ok(()) => (start, end),
        Err(e) => {
            log::warn!("re-encoding clip failed, cutting at keyframes instead: {e}");
            let start = keyframe_before(start);
            let mut command = ffmpeg(app_handle)?;
            command
                .args(["-ss", &format!("{start:.3}")])
                .arg("-i")
                .arg(video)
                .args(["-t", &format!("{:.3}", end - start)])
                .args(["-map", "0", "-c", "copy", "-avoid_negative_ts", "make_zero", "-movflags", "+faststart"])
                .arg(&output);
            if let Err(e) = run(command) {
                _ = fs::remove_file(&output);
                return Err(e);
            }
            (start, end)
        }
    };

    save_derived_metadata(video, &output, &[segment]);
    Ok(output)
}

pub fn create_highlight(
    app_handle: &AppHandle,
    video: &Path,
    metadata: &GameMetadata,
    options: &HighlightOptions,
) -> Result<Option<PathBuf>> {
    let segments = segments(&highlight_times(metadata, options), options.before_secs, options.after_secs);
    if segments.is_empty() {
        return Ok(None);
    }

    let _guard = FFMPEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let output = highlight_path(video);
    let parts_dir = video.with_file_name(HIGHLIGHTS_FOLDER).join(format!(".parts_{}", stem(video)));
    fs::create_dir_all(&parts_dir)?;

    let result = (|| -> Result<()> {
        let mut list = fs::File::create(parts_dir.join("list.txt"))?;
        for (index, (start, end)) in segments.iter().enumerate() {
            let part = parts_dir.join(format!("{index}.mp4"));
            let mut command = ffmpeg(app_handle)?;
            command
                .args(["-ss", &format!("{start:.3}")])
                .arg("-i")
                .arg(video)
                .args(["-t", &format!("{:.3}", end - start)])
                .args(["-map", "0", "-c", "copy", "-avoid_negative_ts", "make_zero"])
                .arg(&part);
            run(command)?;
            writeln!(list, "file '{index}.mp4'")?;
        }
        drop(list);

        let mut command = ffmpeg(app_handle)?;
        command
            .args(["-f", "concat", "-safe", "0", "-i"])
            .arg(parts_dir.join("list.txt"))
            .args(["-map", "0", "-c", "copy", "-movflags", "+faststart"])
            .arg(&output);
        run(command)
    })();

    _ = fs::remove_dir_all(&parts_dir);
    result?;
    save_derived_metadata(video, &output, &segments);
    Ok(Some(output))
}

pub fn after_game(app_handle: &AppHandle, video: &Path) {
    let Ok(metadata) = action::get_recording_metadata(video, false) else { return };

    let track_count = audio_track_names(&metadata).len();
    if track_count > 0 {
        if let Err(e) = extract_audio_tracks(app_handle, video, track_count) {
            log::error!("failed to extract audio tracks: {e}");
        }
    }

    let settings = app_handle.state::<SettingsWrapper>();
    if let MetadataFile::Metadata(game_metadata) = &metadata {
        if settings.auto_highlight() {
            match create_highlight(app_handle, video, game_metadata, &settings.highlight_options()) {
                Ok(Some(path)) => log::info!("highlight created: {}", path.display()),
                Ok(None) => log::info!("no highlight events"),
                Err(e) => log::error!("failed to create highlight: {e}"),
            }
        }
    }

    if let Some(video_id) = video.file_name().map(|name| name.to_string_lossy().into_owned()) {
        if let Err(e) = app_handle.send_event(AppEvent::MetadataChanged { payload: vec![video_id] }) {
            log::error!("failed to send event: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{remap, segments};

    #[test]
    fn starts_on_keyframes_and_merges_overlaps() {
        assert_eq!(segments(&[10.0, 14.0, 40.0], 5.0, 3.0), vec![(4.0, 17.0), (34.0, 43.0)]);
    }

    #[test]
    fn clamps_to_start_of_video() {
        assert_eq!(segments(&[2.0], 5.0, 3.0), vec![(0.0, 5.0)]);
    }

    #[test]
    fn touching_segments_merge() {
        assert_eq!(segments(&[10.0, 18.0], 5.0, 3.0), vec![(4.0, 21.0)]);
    }

    #[test]
    fn separate_segments_never_overlap() {
        assert_eq!(segments(&[10.0, 19.5], 5.0, 3.0), vec![(4.0, 13.0), (14.0, 22.5)]);
    }

    #[test]
    fn empty_input() {
        assert!(segments(&[], 5.0, 3.0).is_empty());
    }

    #[test]
    fn remaps_times_into_joined_video() {
        let joined = [(4.0, 13.0), (34.0, 43.0)];
        assert_eq!(remap(10.0, &joined), Some(6.0));
        assert_eq!(remap(40.0, &joined), Some(15.0));
        assert_eq!(remap(20.0, &joined), None);
        assert_eq!(remap(50.0, &joined), None);
    }
}

use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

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
pub const DISCORD_FOLDER: &str = "discord";
pub const DISCORD_LIMIT_BYTES: u64 = 20_000_000;
const DISCORD_TARGET_BYTES: f64 = 18_500_000.0;
const DISCORD_AUDIO_KBPS: f64 = 96.0;
const DISCORD_ENCODERS: [&str; 4] = ["h264_nvenc", "h264_amf", "h264_qsv", "libopenh264"];
const THUMBS_FOLDER: &str = ".thumbs";
const KEYFRAME_INTERVAL_SECS: f64 = 2.0;

static FFMPEG_LOCK: Mutex<()> = Mutex::new(());
static THUMB_LOCK: Mutex<()> = Mutex::new(());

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

fn thumb_path(video: &Path) -> PathBuf {
    video.with_file_name(THUMBS_FOLDER).join(format!("{}.jpg", stem(video)))
}

fn duration_path(video: &Path) -> PathBuf {
    video.with_file_name(THUMBS_FOLDER).join(format!("{}.txt", stem(video)))
}

pub fn rename_sidecars(video: &Path, new_video: &Path) {
    let renames = [
        (tracks_dir(video), tracks_dir(new_video)),
        (thumb_path(video), thumb_path(new_video)),
        (duration_path(video), duration_path(new_video)),
    ];
    for (from, to) in renames {
        if from.exists() {
            if let Err(e) = fs::rename(&from, &to) {
                log::warn!("failed to rename {}: {e}", from.display());
            }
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
    for file in [thumb_path(video), duration_path(video)] {
        if file.is_file() {
            if let Err(e) = fs::remove_file(&file) {
                log::warn!("failed to delete {}: {e}", file.display());
            }
        }
    }
}

fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .take(120)
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        String::from("video")
    } else {
        trimmed.to_string()
    }
}

pub fn video_title(app_handle: &AppHandle, kind: &str, metadata: &GameMetadata) -> String {
    let queue = crate::names::queue_name(i64::from(metadata.queue.id), metadata.queue.is_ranked);
    if let Some(tft) = &metadata.tft {
        let mut parts = vec![kind.to_string(), String::from("TFT")];
        if let Some(placement) = tft.placement {
            parts.push(crate::names::ordinal(placement));
        }
        if metadata.queue.id > 0 && !queue.starts_with("Queue ") {
            parts.push(queue);
        }
        let title = parts.join(" - ");
        return sanitize_file_name(&title);
    }
    let stats = &metadata.stats;
    sanitize_file_name(&format!(
        "{kind} - {} - {}_{}_{} - {}",
        crate::names::champion_name(app_handle, metadata),
        stats.kills,
        stats.deaths,
        stats.assists,
        crate::names::queue_name(i64::from(metadata.queue.id), metadata.queue.is_ranked)
    ))
}

fn ascii_or(text: &str, fallback: &str) -> String {
    let ascii: String = text.chars().filter(char::is_ascii).collect();
    let trimmed = ascii.trim();
    if trimmed.is_empty() {
        String::from(fallback)
    } else {
        trimmed.to_string()
    }
}

pub fn unique_video_path(folder: &Path, title: &str) -> PathBuf {
    let mut candidate = folder.join(format!("{title}.mp4"));
    let mut number = 2;
    while candidate.exists() || candidate.with_extension("json").exists() {
        candidate = folder.join(format!("{title} ({number}).mp4"));
        number += 1;
    }
    candidate
}

fn rename_finished_recording(app_handle: &AppHandle, video: &Path, metadata: &GameMetadata) -> Option<PathBuf> {
    let folder = video.parent()?;
    let target = unique_video_path(folder, &video_title(app_handle, "Full", metadata));
    let new_name = target.file_name()?.to_string_lossy().into_owned();
    for _ in 0..15 {
        match action::rename_recording(video.to_path_buf(), new_name.clone()) {
            Ok(true) => {
                if let Some(old_name) = video.file_name() {
                    let payload = serde_json::json!({ "from": old_name.to_string_lossy(), "to": new_name });
                    if let Err(e) = tauri::Emitter::emit(app_handle, "video-renamed", payload) {
                        log::warn!("failed to send rename event: {e}");
                    }
                }
                return Some(target);
            }
            Ok(false) => return None,
            Err(e) => {
                log::warn!("recording not renamed yet: {e}");
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    None
}

pub struct Thumbnail {
    pub path: PathBuf,
    pub duration: f64,
}

fn parse_duration(log: &str) -> Option<f64> {
    let value = log.split("Duration:").nth(1)?.split(',').next()?.trim();
    let mut parts = value.split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

pub fn thumbnail(app_handle: &AppHandle, video: &Path) -> Result<Thumbnail> {
    let path = thumb_path(video);
    let duration_file = duration_path(video);
    let cached = || -> Option<Thumbnail> {
        if !path.is_file() {
            return None;
        }
        let duration = fs::read_to_string(&duration_file).ok()?.trim().parse().ok()?;
        Some(Thumbnail {
            path: path.clone(),
            duration,
        })
    };
    if let Some(thumbnail) = cached() {
        return Ok(thumbnail);
    }

    let _guard = THUMB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(thumbnail) = cached() {
        return Ok(thumbnail);
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut command = ffmpeg(app_handle)?;
    command
        .args(["-loglevel", "info", "-ss", "0.5", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4"])
        .arg(&path);
    let output = command.output().context("failed to start ffmpeg")?;
    let log = String::from_utf8_lossy(&output.stderr);
    let duration = parse_duration(&log).unwrap_or(0.0);
    if !output.status.success() || !path.is_file() {
        bail!("thumbnail failed: {log}");
    }
    fs::write(&duration_file, duration.to_string())?;
    Ok(Thumbnail { path, duration })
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

pub fn progress_seconds(line: &str) -> Option<f64> {
    let value = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))?;
    value.trim().parse::<f64>().ok().map(|micros| micros / 1_000_000.0)
}

fn run_with_progress(mut command: Command, on_seconds: &dyn Fn(f64)) -> Result<()> {
    use std::io::{BufRead, BufReader};
    command.stdout(Stdio::piped());
    let mut child = command.spawn().context("failed to start ffmpeg")?;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            if let Some(seconds) = progress_seconds(&line) {
                on_seconds(seconds);
            }
        }
    }
    let output = child.wait_with_output().context("ffmpeg did not finish")?;
    if !output.status.success() {
        bail!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

pub fn audio_track_names(metadata: &MetadataFile) -> Vec<String> {
    match metadata {
        MetadataFile::Metadata(metadata) => metadata.audio_tracks.clone(),
        MetadataFile::Deferred(deferred) => deferred.audio_tracks.clone(),
        MetadataFile::NoData(no_data) => no_data.audio_tracks.clone(),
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

fn save_derived_metadata(source: &Path, output: &Path, segments: &[(f64, f64)], keep_tracks: bool) {
    let metadata = match action::get_recording_metadata(source, false) {
        Ok(MetadataFile::Metadata(metadata)) => {
            let mut derived = derived_metadata(&metadata, segments);
            if !keep_tracks {
                derived.audio_tracks.clear();
            }
            MetadataFile::Metadata(derived)
        }
        Ok(MetadataFile::NoData(source)) => MetadataFile::NoData(crate::recorder::NoData {
            favorite: false,
            audio_tracks: if keep_tracks { source.audio_tracks } else { vec![] },
        }),
        _ => MetadataFile::NoData(crate::recorder::NoData {
            favorite: false,
            audio_tracks: vec![],
        }),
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

fn derived_folder(video: &Path, folder: &str) -> PathBuf {
    let is_derived = |name: &std::ffi::OsStr| name == HIGHLIGHTS_FOLDER || name == CLIPS_FOLDER || name == DISCORD_FOLDER;
    match video.parent() {
        Some(parent) if parent.file_name().is_some_and(is_derived) => parent.with_file_name(folder),
        Some(parent) => parent.join(folder),
        None => PathBuf::from(folder),
    }
}

fn clips_folder(video: &Path) -> PathBuf {
    derived_folder(video, CLIPS_FOLDER)
}

#[derive(Debug, PartialEq)]
pub struct DiscordPlan {
    pub video_kbps: u32,
    pub max_height: u32,
}

pub fn discord_plan(duration: f64, target_bytes: f64) -> Option<DiscordPlan> {
    if duration <= 0.0 {
        return None;
    }
    let total_kbps = target_bytes * 8.0 / duration / 1000.0;
    let video_kbps = (total_kbps * 0.97 - DISCORD_AUDIO_KBPS).floor();
    if video_kbps < 150.0 {
        return None;
    }
    let max_height = match video_kbps {
        v if v >= 3000.0 => 1080,
        v if v >= 1500.0 => 720,
        v if v >= 700.0 => 540,
        v if v >= 350.0 => 480,
        _ => 360,
    };
    Some(DiscordPlan {
        video_kbps: video_kbps as u32,
        max_height,
    })
}

fn discord_audio_args(track_count: usize, muted: &[usize]) -> Vec<String> {
    let encode = ["-c:a", "aac", "-b:a", "96k", "-ac", "2"].map(String::from);
    if track_count == 0 || muted.is_empty() {
        let mut args = vec![String::from("-map"), String::from("0:a:0?")];
        args.extend(encode);
        return args;
    }
    let (mut args, _) = audio_args(track_count, muted);
    if let Some(position) = args.iter().position(|arg| arg == "-c:a") {
        args.truncate(position);
        if !args.iter().any(|arg| arg == "-an") {
            args.extend(encode);
        }
    }
    args
}

#[derive(Debug)]
pub enum DiscordError {
    TooLong,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for DiscordError {
    fn from(e: anyhow::Error) -> Self {
        Self::Failed(e)
    }
}

impl From<std::io::Error> for DiscordError {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e.into())
    }
}

pub fn compress_for_discord(
    app_handle: &AppHandle,
    video: &Path,
    muted: &[usize],
    on_progress: &dyn Fn(f64, u32),
) -> Result<PathBuf, DiscordError> {
    let duration = thumbnail(app_handle, video)?.duration;
    let metadata = action::get_recording_metadata(video, false).ok();
    let track_count = metadata.as_ref().map_or(0, |metadata| audio_track_names(metadata).len());
    let audio = discord_audio_args(track_count, muted);

    let _guard = FFMPEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let folder = derived_folder(video, DISCORD_FOLDER);
    fs::create_dir_all(&folder)?;
    let output = unique_video_path(
        &folder,
        &sanitize_file_name(&format!("Discord - {}", ascii_or(&stem(video), "Video"))),
    );

    let mut target = DISCORD_TARGET_BYTES;
    let mut encoders: Vec<&str> = DISCORD_ENCODERS.to_vec();
    for attempt in 1..=4u32 {
        on_progress(0.0, attempt);
        let plan = discord_plan(duration, target).ok_or(DiscordError::TooLong)?;
        let mut last_error = None;
        let mut encoded = false;
        while let Some(&encoder) = encoders.first() {
            let kbps = plan.video_kbps;
            let mut command = ffmpeg(app_handle)?;
            command
                .args(["-progress", "pipe:1", "-nostats"])
                .arg("-i")
                .arg(video)
                .args(["-map", "0:v:0", "-c:v", encoder])
                .args(["-b:v", &format!("{kbps}k"), "-maxrate", &format!("{kbps}k")])
                .args(["-bufsize", &format!("{}k", kbps * 2)])
                .args(["-vf", &format!("scale=-2:'min(ih,{})'", plan.max_height)])
                .args(["-fpsmax", "30", "-pix_fmt", "yuv420p"]);
            if encoder == "h264_nvenc" {
                command.args(["-rc", "cbr", "-preset", "p5"]);
            }
            command.args(&audio).args(["-movflags", "+faststart"]).arg(&output);
            let report = |seconds: f64| on_progress((seconds / duration).clamp(0.0, 1.0), attempt);
            match run_with_progress(command, &report) {
                Ok(()) => {
                    encoded = true;
                    break;
                }
                Err(e) => {
                    log::warn!("{encoder} failed: {e}");
                    last_error = Some(e);
                    encoders.remove(0);
                }
            }
        }
        if !encoded {
            _ = fs::remove_file(&output);
            return Err(DiscordError::Failed(
                last_error.unwrap_or_else(|| anyhow::anyhow!("no encoder available")),
            ));
        }

        let size = fs::metadata(&output)?.len();
        if size <= DISCORD_LIMIT_BYTES {
            save_derived_metadata(video, &output, &[(0.0, f64::MAX)], false);
            return Ok(output);
        }
        target *= DISCORD_LIMIT_BYTES as f64 * 0.92 / size as f64;
    }
    _ = fs::remove_file(&output);
    Err(DiscordError::Failed(anyhow::anyhow!("could not fit into the size limit")))
}

fn audio_args(track_count: usize, muted: &[usize]) -> (Vec<String>, bool) {
    let owned = |args: &[&str]| args.iter().map(|arg| (*arg).to_string()).collect::<Vec<_>>();
    if track_count == 0 || muted.is_empty() {
        return (owned(&["-map", "0:a?", "-c:a", "copy"]), true);
    }
    let enabled: Vec<usize> = (1..=track_count).filter(|track| !muted.contains(track)).collect();
    match enabled.as_slice() {
        [] => (owned(&["-an"]), false),
        [track] => (
            vec![
                String::from("-map"),
                format!("0:a:{track}"),
                String::from("-c:a"),
                String::from("copy"),
            ],
            false,
        ),
        tracks => {
            let inputs: String = tracks.iter().map(|track| format!("[0:a:{track}]")).collect();
            let filter = format!("{inputs}amix=inputs={}:normalize=0[mix]", tracks.len());
            (
                vec![
                    String::from("-filter_complex"),
                    filter,
                    String::from("-map"),
                    String::from("[mix]"),
                    String::from("-c:a"),
                    String::from("aac"),
                    String::from("-b:a"),
                    String::from("192k"),
                ],
                false,
            )
        }
    }
}

pub fn export_video(app_handle: &AppHandle, video: &Path, range: Option<(f64, f64)>, muted: &[usize]) -> Result<PathBuf> {
    let metadata = action::get_recording_metadata(video, false).ok();
    let track_count = metadata.as_ref().map_or(0, |metadata| audio_track_names(metadata).len());
    let (audio, keep_tracks) = audio_args(track_count, muted);

    let _guard = FFMPEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let folder = clips_folder(video);
    fs::create_dir_all(&folder)?;
    let title = match (&metadata, range) {
        (Some(MetadataFile::Metadata(game)), Some(_)) => video_title(app_handle, "Clip", game),
        (_, Some(_)) => sanitize_file_name(&format!("Clip - {}", ascii_or(&stem(video), "Video"))),
        (_, None) => sanitize_file_name(&format!("{} (audio edited)", ascii_or(&stem(video), "Video"))),
    };
    let output = unique_video_path(&folder, &title);

    let build = |start: Option<f64>, end: Option<f64>, reencode: bool| -> Result<Command> {
        let mut command = ffmpeg(app_handle)?;
        if let Some(start) = start {
            command.args(["-ss", &format!("{start:.3}")]);
        }
        command.arg("-i").arg(video);
        if let (Some(start), Some(end)) = (start, end) {
            command.args(["-t", &format!("{:.3}", end - start)]);
        }
        command.args(["-map", "0:v:0"]);
        if reencode {
            command.args(["-c:v", "h264_nvenc", "-preset", "p5", "-rc", "constqp", "-qp", "20"]);
        } else {
            command.args(["-c:v", "copy", "-avoid_negative_ts", "make_zero"]);
        }
        command.args(&audio).args(["-movflags", "+faststart"]).arg(&output);
        Ok(command)
    };

    let segment = match range {
        None => {
            if let Err(e) = run(build(None, None, false)?) {
                _ = fs::remove_file(&output);
                return Err(e);
            }
            (0.0, f64::MAX)
        }
        Some((start, end)) => match run(build(Some(start), Some(end), true)?) {
            Ok(()) => (start, end),
            Err(e) => {
                log::warn!("re-encoding clip failed, cutting at keyframes instead: {e}");
                let start = keyframe_before(start);
                if let Err(e) = run(build(Some(start), Some(end), false)?) {
                    _ = fs::remove_file(&output);
                    return Err(e);
                }
                (start, end)
            }
        },
    };

    save_derived_metadata(video, &output, &[segment], keep_tracks);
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

    let highlights = video.with_file_name(HIGHLIGHTS_FOLDER);
    fs::create_dir_all(&highlights)?;
    let output = unique_video_path(&highlights, &video_title(app_handle, "Highlight", metadata));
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
    save_derived_metadata(video, &output, &segments, true);
    Ok(Some(output))
}

pub fn after_game(app_handle: &AppHandle, video: &Path) {
    let Ok(metadata) = action::get_recording_metadata(video, false) else { return };
    let renamed = match &metadata {
        MetadataFile::Metadata(game) => rename_finished_recording(app_handle, video, game),
        _ => None,
    };
    let video = renamed.as_deref().unwrap_or(video);
    if renamed.is_some() {
        if let Err(e) = app_handle.send_event(AppEvent::RecordingsChanged { payload: () }) {
            log::error!("failed to send event: {e}");
        }
    }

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

    if let Err(e) = thumbnail(app_handle, video) {
        log::warn!("failed to create thumbnail: {e}");
    }

    if let Err(e) = app_handle.send_event(AppEvent::RecordingsChanged { payload: () }) {
        log::error!("failed to send event: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        audio_args, discord_audio_args, discord_plan, parse_duration, progress_seconds, remap, sanitize_file_name,
        segments, DiscordPlan,
    };

    #[test]
    fn reads_progress_lines() {
        assert_eq!(progress_seconds("out_time_us=12500000"), Some(12.5));
        assert_eq!(progress_seconds("out_time_ms=3000000"), Some(3.0));
        assert_eq!(progress_seconds("out_time_us=N/A"), None);
        assert_eq!(progress_seconds("frame=10"), None);
    }

    #[test]
    fn plans_bitrate_and_resolution_for_the_discord_limit() {
        assert_eq!(
            discord_plan(30.0, 18_500_000.0),
            Some(DiscordPlan { video_kbps: 4689, max_height: 1080 })
        );
        assert_eq!(discord_plan(60.0, 18_500_000.0).map(|plan| plan.max_height), Some(720));
        assert_eq!(discord_plan(120.0, 18_500_000.0).map(|plan| plan.max_height), Some(540));
        assert_eq!(discord_plan(300.0, 18_500_000.0).map(|plan| plan.max_height), Some(480));
        assert_eq!(discord_plan(1800.0, 18_500_000.0), None);
        assert_eq!(discord_plan(0.0, 18_500_000.0), None);
    }

    #[test]
    fn discord_audio_is_one_mixed_track() {
        assert_eq!(discord_audio_args(4, &[])[..2], ["-map", "0:a:0?"]);
        let mixed = discord_audio_args(4, &[2]);
        assert!(mixed.contains(&String::from("[0:a:1][0:a:3][0:a:4]amix=inputs=3:normalize=0[mix]")));
        assert!(mixed.contains(&String::from("aac")));
        assert_eq!(discord_audio_args(2, &[1, 2]), vec!["-an"]);
    }

    #[test]
    fn keeps_every_track_when_nothing_is_muted() {
        assert_eq!(audio_args(4, &[]), (vec!["-map".into(), "0:a?".into(), "-c:a".into(), "copy".into()], true));
    }

    #[test]
    fn mixes_the_tracks_left_on() {
        let (args, keep) = audio_args(4, &[2, 3]);
        assert!(!keep);
        assert_eq!(args[1], "[0:a:1][0:a:4]amix=inputs=2:normalize=0[mix]");
        assert_eq!(audio_args(4, &[1, 2, 3]).0, vec!["-map", "0:a:4", "-c:a", "copy"]);
        assert_eq!(audio_args(2, &[1, 2]).0, vec!["-an"]);
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(sanitize_file_name("ランク（ソロ/デュオ）: a?"), "ランク（ソロ_デュオ）_ a_");
        assert_eq!(sanitize_file_name("  ..  "), "video");
        assert_eq!(sanitize_file_name("name. "), "name");
    }

    #[test]
    fn reads_duration_from_ffmpeg_log() {
        let log = "Input #0, mov,mp4\n  Duration: 00:02:19.33, start: 0.000000, bitrate: 4642 kb/s";
        assert!((parse_duration(log).unwrap() - 139.33).abs() < 1e-9);
        assert_eq!(parse_duration("nothing"), None);
    }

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

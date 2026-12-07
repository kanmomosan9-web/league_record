use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::app::action;
use crate::recorder::MetadataFile;

const TRASH_FOLDER: &str = ".trash";
const INFO_FILE: &str = "info.json";
const THUMB_FILE: &str = "thumb.jpg";
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    video_id: String,
    deleted_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    id: String,
    video_id: String,
    deleted_at: u64,
    expires_at: u64,
    thumbnail: Option<PathBuf>,
    metadata: Option<MetadataFile>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

fn trash_dir(root: &Path) -> PathBuf {
    root.join(TRASH_FOLDER)
}

fn entry_dir(root: &Path, id: &str) -> Result<PathBuf> {
    let mut components = Path::new(id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => bail!("invalid trash id"),
    }
    let dir = trash_dir(root).join(id);
    if !dir.is_dir() {
        bail!("no such trash entry");
    }
    Ok(dir)
}

fn video_in(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "mp4"))
}

fn read_info(dir: &Path) -> Option<Info> {
    if let Some(info) = fs::read_to_string(dir.join(INFO_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
    {
        return Some(info);
    }
    let video = video_in(dir)?;
    let deleted_at = fs::metadata(dir)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or_else(now_ms, |duration| duration.as_millis() as u64);
    Some(Info {
        video_id: video.file_name()?.to_string_lossy().into_owned(),
        deleted_at,
    })
}

pub fn expires_at(deleted_at: u64, days: u64) -> u64 {
    deleted_at + days * DAY_MS
}

pub fn move_to_trash(root: &Path, video_id: &str, video: &Path) -> Result<()> {
    let name = video.file_name().context("no file name")?;
    let stem = video.file_stem().context("no file name")?.to_string_lossy().into_owned();
    let deleted_at = now_ms();

    let base = trash_dir(root);
    let mut dir = base.join(deleted_at.to_string());
    let mut number = 2;
    while dir.exists() {
        dir = base.join(format!("{deleted_at}_{number}"));
        number += 1;
    }
    fs::create_dir_all(&dir)?;

    if let Err(e) = fs::rename(video, dir.join(name)) {
        _ = fs::remove_dir(&dir);
        return Err(e.into());
    }
    let json = video.with_extension("json");
    if json.is_file() {
        if let Err(e) = fs::rename(&json, dir.join(format!("{stem}.json"))) {
            log::warn!("failed to move metadata to trash: {e}");
        }
    }
    let thumb = video.with_file_name(".thumbs").join(format!("{stem}.jpg"));
    if thumb.is_file() {
        _ = fs::rename(&thumb, dir.join(THUMB_FILE));
    }
    crate::postprocess::delete_sidecars(video);

    let info = Info {
        video_id: video_id.to_string(),
        deleted_at,
    };
    fs::write(dir.join(INFO_FILE), serde_json::to_string(&info)?)?;
    Ok(())
}

pub fn list(root: &Path, days: u64) -> Vec<TrashItem> {
    let Ok(read_dir) = fs::read_dir(trash_dir(root)) else {
        return vec![];
    };
    let mut items: Vec<TrashItem> = read_dir
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let dir = entry.path();
            let info = read_info(&dir)?;
            let video = video_in(&dir)?;
            let thumb = dir.join(THUMB_FILE);
            Some(TrashItem {
                id: entry.file_name().to_string_lossy().into_owned(),
                video_id: info.video_id,
                deleted_at: info.deleted_at,
                expires_at: expires_at(info.deleted_at, days),
                thumbnail: thumb.is_file().then_some(thumb),
                metadata: action::get_recording_metadata(&video, false).ok(),
            })
        })
        .collect();
    items.sort_by(|a, b| b.deleted_at.cmp(&a.deleted_at));
    items
}

pub fn restore(root: &Path, id: &str) -> Result<String> {
    let dir = entry_dir(root, id)?;
    let info = read_info(&dir).context("missing trash info")?;
    let video = video_in(&dir).context("missing video")?;

    let original = Path::new(&info.video_id);
    let folder_name = original
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf);
    let folder = folder_name.as_ref().map_or_else(|| root.to_path_buf(), |name| root.join(name));
    fs::create_dir_all(&folder)?;

    let stem = original
        .file_stem()
        .map_or_else(|| String::from("video"), |stem| stem.to_string_lossy().into_owned());
    let target = crate::postprocess::unique_video_path(&folder, &stem);
    fs::rename(&video, &target)?;
    let json = video.with_extension("json");
    if json.is_file() {
        _ = fs::rename(&json, target.with_extension("json"));
    }
    _ = fs::remove_dir_all(&dir);

    let file_name = target
        .file_name()
        .context("no file name")?
        .to_string_lossy()
        .into_owned();
    Ok(match folder_name {
        Some(name) => format!("{}/{file_name}", name.to_string_lossy().replace('\\', "/")),
        None => file_name,
    })
}

fn remove_entry(dir: &Path) -> Result<()> {
    if let Some(video) = video_in(dir) {
        fs::remove_file(video)?;
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

pub fn delete(root: &Path, id: &str) -> Result<()> {
    remove_entry(&entry_dir(root, id)?)
}

pub fn empty(root: &Path) -> Result<()> {
    let Ok(read_dir) = fs::read_dir(trash_dir(root)) else {
        return Ok(());
    };
    let mut failed = None;
    for entry in read_dir.flatten() {
        if entry.path().is_dir() {
            if let Err(e) = remove_entry(&entry.path()) {
                failed = Some(e);
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

pub fn purge_expired(root: &Path, days: u64) {
    let Ok(read_dir) = fs::read_dir(trash_dir(root)) else {
        return;
    };
    let now = now_ms();
    for entry in read_dir.flatten() {
        let dir = entry.path();
        let Some(info) = read_info(&dir) else { continue };
        if now >= expires_at(info.deleted_at, days) {
            if let Err(e) = remove_entry(&dir) {
                log::warn!("failed to empty trash entry {}: {e}", dir.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{expires_at, DAY_MS};

    #[test]
    fn expires_after_the_chosen_number_of_days() {
        assert_eq!(expires_at(1_000, 30), 1_000 + 30 * DAY_MS);
        assert_eq!(expires_at(1_000, 0), 1_000);
    }
}

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use tauri::{async_runtime, AppHandle, Manager};

use crate::recorder::GameMetadata;

const VERSIONS_URL: &str = "https://ddragon.leagueoflegends.com/api/versions.json";
const CACHE_FILE: &str = "champions_en.json";

static CHAMPIONS: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);

fn cache_path(app_handle: &AppHandle) -> Option<PathBuf> {
    app_handle.path().app_config_dir().ok().map(|dir| dir.join(CACHE_FILE))
}

fn read_cache(app_handle: &AppHandle) -> HashMap<i64, String> {
    cache_path(app_handle)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

async fn download() -> Result<HashMap<i64, String>> {
    let versions: Vec<String> = serde_json::from_str(&reqwest::get(VERSIONS_URL).await?.text().await?)?;
    let version = versions.first().context("no versions")?;
    let url = format!("https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/champion.json");
    let data: serde_json::Value = serde_json::from_str(&reqwest::get(url).await?.text().await?)?;
    Ok(parse_champions(&data))
}

pub fn parse_champions(data: &serde_json::Value) -> HashMap<i64, String> {
    data.get("data")
        .and_then(serde_json::Value::as_object)
        .map(|champions| {
            champions
                .values()
                .filter_map(|champion| {
                    let id = champion.get("key")?.as_str()?.parse().ok()?;
                    let name = champion.get("name")?.as_str()?.to_string();
                    Some((id, name))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn champion_name(app_handle: &AppHandle, metadata: &GameMetadata) -> String {
    let fallback = || {
        if metadata.champion_name.is_ascii() {
            metadata.champion_name.clone()
        } else {
            metadata
                .champion_id
                .map_or_else(|| String::from("Unknown"), |id| format!("Champion {id}"))
        }
    };
    let Some(id) = metadata.champion_id else {
        return fallback();
    };

    let mut champions = CHAMPIONS.lock().unwrap_or_else(|e| e.into_inner());
    let map = champions.get_or_insert_with(|| read_cache(app_handle));
    if let Some(name) = map.get(&id) {
        return name.clone();
    }

    match async_runtime::block_on(download()) {
        Ok(downloaded) if !downloaded.is_empty() => {
            *map = downloaded;
            if let (Some(path), Ok(text)) = (cache_path(app_handle), serde_json::to_string(map)) {
                if let Some(folder) = path.parent() {
                    _ = std::fs::create_dir_all(folder);
                }
                _ = std::fs::write(path, text);
            }
        }
        Ok(_) => log::warn!("champion list was empty"),
        Err(e) => log::warn!("failed to download champion names: {e}"),
    }
    map.get(&id).cloned().unwrap_or_else(fallback)
}

pub fn ordinal(n: i64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

pub fn queue_name(id: i64, ranked: bool) -> String {
    let name = match id {
        -1 | 3140 | 3100 => "Practice Tool",
        0 => "Custom",
        400 => "Normal Draft",
        420 => "Ranked Solo",
        430 => "Normal Blind",
        440 => "Ranked Flex",
        450 => "ARAM",
        480 | 490 => "Quickplay",
        700 => "Clash",
        720 => "ARAM Clash",
        830 | 840 | 850 | 870 | 880 | 890 => "Co-op vs AI",
        900 | 1010 | 1900 => "URF",
        1020 => "One for All",
        1300 => "Nexus Blitz",
        1700 | 1710 => "Arena",
        2300 => "Brawl",
        2400 => "ARAM Mayhem",
        1090 => "Normal TFT",
        1100 => "Ranked TFT",
        1130 => "Hyper Roll",
        1160 => "Double Up",
        1110 | 1111 => "TFT Tutorial",
        1150 | 1170 | 1180 | 1190 | 1210 | 1220 | 6000 | 6100 => "TFT",
        _ if ranked => "Ranked",
        _ => "",
    };
    if name.is_empty() {
        format!("Queue {id}")
    } else {
        String::from(name)
    }
}

#[cfg(test)]
mod tests {
    use super::{ordinal, parse_champions, queue_name};

    #[test]
    fn writes_placements_in_english() {
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(4), "4th");
        assert_eq!(ordinal(8), "8th");
    }

    #[test]
    fn reads_english_names_by_champion_key() {
        let data = serde_json::json!({
            "data": {
                "LeeSin": { "key": "64", "name": "Lee Sin" },
                "MonkeyKing": { "key": "62", "name": "Wukong" }
            }
        });
        let champions = parse_champions(&data);
        assert_eq!(champions.get(&64).map(String::as_str), Some("Lee Sin"));
        assert_eq!(champions.get(&62).map(String::as_str), Some("Wukong"));
    }

    #[test]
    fn names_queues_in_english() {
        assert_eq!(queue_name(420, true), "Ranked Solo");
        assert_eq!(queue_name(3140, false), "Practice Tool");
        assert_eq!(queue_name(0, false), "Custom");
        assert_eq!(queue_name(9999, true), "Ranked");
        assert_eq!(queue_name(9999, false), "Queue 9999");
        assert_eq!(queue_name(1100, true), "Ranked TFT");
        assert_eq!(queue_name(1160, false), "Double Up");
    }
}

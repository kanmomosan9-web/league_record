use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use riot_datatypes::lcu::Player;
use riot_datatypes::{MatchId, Queue};
use riot_local_auth::Credentials;
use serde_json::Value;
use shaco::rest::LcuRestClient;
use tauri::{async_runtime, AppHandle, Listener, Manager};

use crate::app::{action, AppEvent, EventManager};
use crate::recorder::{GameMetadata, MetadataFile, TftResult};
use crate::state::CurrentlyRecording;

pub const GAME_EXE: &str = "TFTClient-Win64-Shipping.exe";
const LAUNCHER_EXE: &str = "TFTClient.exe";
const POLL: Duration = Duration::from_secs(2);
const IN_GAME: &[&str] = &["GameStart", "InProgress", "Reconnect"];

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TftStatus {
    pub running: bool,
    pub window: bool,
    pub source: Option<String>,
    pub api: String,
    pub phase: Option<String>,
    pub game_id: Option<i64>,
    pub recording: bool,
    pub last_result: Option<String>,
    pub notes: Vec<String>,
}

static STATUS: Mutex<Option<TftStatus>> = Mutex::new(None);
static LAST_RESULT: Mutex<Option<String>> = Mutex::new(None);

pub fn status() -> TftStatus {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

fn set_last_result(text: String) {
    log::info!("tft: {text}");
    *LAST_RESULT.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
}

struct Active {
    output: PathBuf,
    started: Instant,
    game_id: Option<i64>,
    queue: Option<Value>,
    marks: Arc<Mutex<Vec<f64>>>,
    listener: tauri::EventId,
    credentials: Option<Credentials>,
}

#[derive(Clone)]
struct Found {
    pid: u32,
    at: Instant,
    credentials: Option<Credentials>,
    source: Option<String>,
    notes: Vec<String>,
}

static FOUND: Mutex<Option<Found>> = Mutex::new(None);

fn process_path(exe: &str) -> Option<PathBuf> {
    process(exe).map(|(_, path)| path)
}

fn process(exe: &str) -> Option<(u32, PathBuf)> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut pid = None;
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case(exe) {
                pid = Some(entry.th32ProcessID);
                break;
            }
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        _ = CloseHandle(snapshot);
    }

    let pid = pid?;
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let result =
        unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size) };
    unsafe {
        _ = CloseHandle(process);
    }
    result.ok()?;
    Some((pid, PathBuf::from(String::from_utf16_lossy(&buffer[..size as usize]))))
}

pub fn lockfile_near(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .take(7)
        .map(|dir| dir.join("lockfile"))
        .find(|path| path.is_file())
}

fn find_lockfile() -> Option<PathBuf> {
    [GAME_EXE, LAUNCHER_EXE]
        .iter()
        .filter_map(|exe| process_path(exe))
        .find_map(|path| lockfile_near(&path))
}

pub fn credentials_from_args<'a>(args: impl IntoIterator<Item = &'a str>) -> (Option<Credentials>, Vec<&'static str>) {
    let mut port = None;
    let mut token = None;
    let mut flags = Vec::new();
    for arg in args {
        for part in arg.split_whitespace() {
            let part = part.trim_matches('"');
            if let Some(value) = part.strip_prefix("--app-port=") {
                port = value.parse::<u16>().ok();
                flags.push("--app-port");
            } else if let Some(value) = part.strip_prefix("--remoting-auth-token=") {
                token = Some(value.to_string());
                flags.push("--remoting-auth-token");
            } else if part.starts_with("--riotclient-app-port=") {
                flags.push("--riotclient-app-port");
            } else if part.starts_with("--riotclient-auth-token=") {
                flags.push("--riotclient-auth-token");
            }
        }
    }
    let credentials = match (port, token) {
        (Some(port), Some(token)) => Some(Credentials { token, port }),
        _ => None,
    };
    (credentials, flags)
}

fn is_tft_product(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    id.contains("tft") || id.contains("teamfight")
}

async fn from_riot_client(notes: &mut Vec<String>) -> Option<Credentials> {
    let Ok(riot) = riot_local_auth::riot::try_get_credentials() else {
        notes.push(String::from("Riot Client：見つかりません"));
        return None;
    };
    let rc = LcuRestClient::from(&riot);
    let sessions = match rc.get::<Value>("/product-session/v1/external-sessions").await {
        Ok(sessions) => sessions,
        Err(e) => {
            notes.push(format!("Riot Client：接続できません（{e}）"));
            return None;
        }
    };
    let entries: Vec<&Value> = match &sessions {
        Value::Object(map) => map.values().collect(),
        Value::Array(list) => list.iter().collect(),
        _ => vec![],
    };
    let products: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry.get("productId").and_then(Value::as_str).map(str::to_owned))
        .collect();
    notes.push(format!(
        "Riot Clientで動いているもの：{}",
        if products.is_empty() { String::from("なし") } else { products.join(", ") }
    ));
    for entry in entries {
        let product = entry.get("productId").and_then(Value::as_str).unwrap_or_default();
        if !is_tft_product(product) {
            continue;
        }
        let args: Vec<&str> = entry
            .get("launchConfiguration")
            .and_then(|c| c.get("arguments"))
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let (credentials, flags) = credentials_from_args(args);
        notes.push(format!(
            "{product} の起動情報：{}",
            if flags.is_empty() { String::from("接続情報なし") } else { flags.join(" ") }
        ));
        notes.push(format!("{product} の起動の詳細：{}", describe(entry)));
        if credentials.is_some() {
            return credentials;
        }
    }
    None
}

fn from_command_line(notes: &mut Vec<String>) -> Option<Credentials> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process -Filter \"Name like 'TFTClient%'\" | ForEach-Object { $_.CommandLine }",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (credentials, flags) = credentials_from_args(text.lines());
    notes.push(format!(
        "TFTの起動オプション：{}",
        if flags.is_empty() { String::from("接続情報なし") } else { flags.join(" ") }
    ));
    credentials
}

async fn locate(pid: u32) -> Found {
    let mut notes = Vec::new();
    if let Some(path) = find_lockfile() {
        let credentials = std::fs::read_to_string(&path)
            .ok()
            .and_then(|content| Credentials::try_from(content).ok());
        if credentials.is_some() {
            return Found { pid, at: Instant::now(), credentials, source: Some(String::from("TFTのlockfile")), notes };
        }
    }
    notes.push(String::from("TFTのlockfile：見つかりません"));
    if let Some(credentials) = from_riot_client(&mut notes).await {
        return Found {
            pid,
            at: Instant::now(),
            credentials: Some(credentials),
            source: Some(String::from("Riot Client経由")),
            notes,
        };
    }
    if let Some(credentials) = from_command_line(&mut notes) {
        return Found {
            pid,
            at: Instant::now(),
            credentials: Some(credentials),
            source: Some(String::from("TFTの起動オプション")),
            notes,
        };
    }
    Found { pid, at: Instant::now(), credentials: None, source: None, notes }
}

async fn current_found(pid: u32, retry: bool) -> Found {
    let cached = FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(found) = cached {
        let fresh = found.pid == pid && (found.credentials.is_some() || found.at.elapsed() < Duration::from_secs(120));
        if fresh && !retry {
            return found;
        }
    }
    let found = locate(pid).await;
    *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some(found.clone());
    found
}

fn client(credentials: &Credentials) -> LcuRestClient {
    LcuRestClient::from(credentials)
}

pub fn find_game_status(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => map
            .get("gameStatus")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| map.values().find_map(find_game_status)),
        Value::Array(list) => list.iter().find_map(find_game_status),
        _ => None,
    }
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn is_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["token", "auth", "password", "secret", "cookie", "puuid", "name", "tag", "private"]
        .iter()
        .any(|word| key.contains(word))
        || key == "pid"
        || key == "id"
}

pub fn describe(value: &Value) -> String {
    match value {
        Value::Object(map) => map
            .iter()
            .filter(|(key, _)| !is_secret(key) && key.as_str() != "launchConfiguration")
            .map(|(key, value)| match value {
                Value::String(text) => format!("{key}={}", text.chars().take(30).collect::<String>()),
                Value::Number(number) => format!("{key}={number}"),
                Value::Bool(flag) => format!("{key}={flag}"),
                Value::Null => format!("{key}=null"),
                Value::Object(_) => format!("{key}{{…}}"),
                Value::Array(list) => format!("{key}[{}]", list.len()),
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string().chars().take(60).collect(),
    }
}

pub fn presence_status(presence: &Value) -> Option<String> {
    if let Some(status) = find_game_status(presence) {
        return Some(status);
    }
    let private = presence.get("private").and_then(Value::as_str)?;
    let decoded = decode_base64(private)?;
    let inner: Value = serde_json::from_slice(&decoded).ok()?;
    find_game_status(&inner).or_else(|| {
        ["sessionLoopState", "partyState", "state", "phase"]
            .iter()
            .find_map(|key| find_key(&inner, key))
    })
}

fn find_key(value: &Value, wanted: &str) -> Option<String> {
    match value {
        Value::Object(map) => map
            .get(wanted)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| map.values().find_map(|v| find_key(v, wanted))),
        Value::Array(list) => list.iter().find_map(|v| find_key(v, wanted)),
        _ => None,
    }
}

async fn presence_phase(notes: &mut Vec<String>) -> Option<String> {
    let Ok(riot) = riot_local_auth::riot::try_get_credentials() else {
        notes.push(String::from("状態表示：Riot Clientが見つかりません"));
        return None;
    };
    let rc = LcuRestClient::from(&riot);
    let me = match rc.get::<Value>("/chat/v1/me").await {
        Ok(me) => me,
        Err(e) => {
            notes.push(format!("状態表示（自分）：読めません（{e}）"));
            Value::Null
        }
    };
    let mut product = me.get("product").and_then(Value::as_str).unwrap_or_default().to_string();
    let mut status = presence_status(&me);
    if !me.is_null() {
        notes.push(format!(
            "状態表示（自分）：product={} / status={} / {}",
            if product.is_empty() { "-" } else { &product },
            status.as_deref().unwrap_or("なし"),
            describe(&me)
        ));
    }
    let puuid = me.get("puuid").and_then(Value::as_str).map(str::to_owned);
    match rc.get::<Value>("/chat/v4/presences").await {
        Ok(list) => {
            let mine = list
                .get("presences")
                .and_then(Value::as_array)
                .and_then(|all| {
                    all.iter()
                        .find(|p| puuid.is_some() && p.get("puuid").and_then(Value::as_str) == puuid.as_deref())
                })
                .cloned();
            match mine {
                Some(presence) => {
                    let p_product = presence.get("product").and_then(Value::as_str).unwrap_or_default().to_string();
                    let p_status = presence_status(&presence);
                    notes.push(format!(
                        "状態表示（一覧）：product={} / status={}",
                        if p_product.is_empty() { "-" } else { &p_product },
                        p_status.as_deref().unwrap_or("なし")
                    ));
                    if status.is_none() {
                        status = p_status;
                        product = p_product;
                    }
                }
                None => notes.push(String::from("状態表示（一覧）：自分が見つかりません")),
            }
        }
        Err(e) => notes.push(format!("状態表示（一覧）：読めません（{e}）")),
    }
    if !is_tft_product(&product) {
        return None;
    }
    status.map(|s| if s.eq_ignore_ascii_case("inGame") || s.eq_ignore_ascii_case("INGAME") { String::from("InProgress") } else { s })
}

pub fn phase_of(session: &Value) -> Option<String> {
    session.get("phase").and_then(Value::as_str).map(str::to_owned)
}

pub fn game_id_of(session: &Value) -> Option<i64> {
    session
        .get("gameData")
        .and_then(|data| data.get("gameId"))
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
}

pub fn is_in_game(phase: Option<&str>) -> bool {
    phase.is_some_and(|phase| IN_GAME.contains(&phase))
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    text.chars().take(160).collect()
}

async fn read_phase(lcu: &LcuRestClient) -> (Option<String>, Option<Value>, String) {
    match lcu.get::<Value>("/lol-gameflow/v1/session").await {
        Ok(session) => {
            if let Some(phase) = phase_of(&session) {
                return (Some(phase), Some(session), String::from("接続できました"));
            }
            match lcu.get::<Value>("/lol-gameflow/v1/gameflow-phase").await {
                Ok(Value::String(phase)) => (Some(phase), None, String::from("接続できました")),
                Ok(other) => (None, None, format!("接続できましたが、試合の状態が分かりません: {}", short(&other))),
                Err(e) => (None, None, format!("接続できましたが、試合の状態が分かりません: {e}")),
            }
        }
        Err(e) => (None, None, format!("接続できません: {e}")),
    }
}

pub fn spawn(app_handle: AppHandle) {
    async_runtime::spawn(async move {
        let mut active: Option<Active> = None;
        let mut out_of_game = 0u32;
        let mut failures = 0u32;
        loop {
            tokio::time::sleep(POLL).await;

            let pid = process(GAME_EXE).or_else(|| process(LAUNCHER_EXE)).map(|(pid, _)| pid);
            let window = crate::manual::find_window(GAME_EXE);
            let mut status = TftStatus {
                running: pid.is_some(),
                window: window.is_some(),
                api: String::from("TFTが起動していません"),
                ..Default::default()
            };

            let mut phase = None;
            let mut session = None;
            let mut credentials = None;
            if let Some(pid) = pid {
                let found = current_found(pid, failures >= 3).await;
                if failures >= 3 {
                    failures = 0;
                }
                status.source = found.source.clone();
                status.notes = found.notes.clone();
                credentials = found.credentials.clone();
                status.api = String::from("TFTとつなぐ方法が見つかりません");
                if let Some(credentials) = &credentials {
                    let (p, s, message) = read_phase(&client(credentials)).await;
                    if p.is_none() {
                        failures += 1;
                    } else {
                        failures = 0;
                    }
                    phase = p;
                    session = s;
                    status.api = message;
                }
                if phase.is_none() {
                    phase = presence_phase(&mut status.notes).await;
                    if phase.is_some() {
                        status.api = String::from("Riot Clientの状態表示で判断しています");
                    }
                }
            } else {
                *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            status.phase = phase.clone();
            status.game_id = session.as_ref().and_then(game_id_of);
            status.last_result = LAST_RESULT.lock().unwrap_or_else(|e| e.into_inner()).clone();

            let in_game = is_in_game(phase.as_deref());
            match active.take() {
                None => {
                    let busy = crate::manual::is_active() || app_handle.state::<CurrentlyRecording>().get().is_some();
                    if in_game && !busy {
                        if let Some((hwnd, title)) = window {
                            active = start(&app_handle, hwnd, title, session.as_ref(), credentials);
                        }
                    }
                }
                Some(current) => {
                    let still_ours = crate::manual::current_output().as_deref() == Some(current.output.as_path());
                    out_of_game = if in_game { 0 } else { out_of_game + 1 };
                    if !still_ours || out_of_game >= 2 {
                        out_of_game = 0;
                        finish(&app_handle, current, still_ours);
                    } else {
                        active = Some(current);
                    }
                }
            }
            status.recording = active.is_some();
            *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
        }
    });
}

fn start(
    app_handle: &AppHandle,
    hwnd: isize,
    title: String,
    session: Option<&Value>,
    credentials: Option<Credentials>,
) -> Option<Active> {
    let file_title = format!("Full - TFT - {}", chrono::Local::now().format("%Y-%m-%d %H-%M-%S"));
    let target = crate::manual::Target::Window { hwnd, title };
    match crate::manual::start_titled(app_handle, target, Some(file_title)) {
        Ok(output) => {
            set_last_result(String::from("試合が始まったので録画を開始しました"));
            let marks = Arc::new(Mutex::new(Vec::new()));
            let started = Instant::now();
            let listener = app_handle.listen("shortcut-event", {
                let marks = Arc::clone(&marks);
                move |_| {
                    marks
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(started.elapsed().as_secs_f64() * 1000.0);
                }
            });
            Some(Active {
                output,
                started,
                game_id: session.and_then(game_id_of),
                queue: session.and_then(|s| s.get("gameData")).and_then(|d| d.get("queue")).cloned(),
                marks,
                listener,
                credentials,
            })
        }
        Err(e) => {
            set_last_result(format!("録画を開始できませんでした: {e}"));
            None
        }
    }
}

fn finish(app_handle: &AppHandle, active: Active, still_ours: bool) {
    app_handle.unlisten(active.listener);
    if still_ours {
        crate::manual::stop_without_postprocess(app_handle);
    }
    let length = active.started.elapsed().as_secs();
    set_last_result(format!("試合が終わったので録画を止めました（{} 分 {} 秒）", length / 60, length % 60));

    let app_handle = app_handle.clone();
    async_runtime::spawn(async move {
        let result = collect_result(&active).await;
        let metadata = build_metadata(&active, result.as_ref()).await;
        let video = active.output.clone();
        let audio_tracks = match action::get_recording_metadata(&video, false) {
            Ok(MetadataFile::NoData(no_data)) => no_data.audio_tracks,
            Ok(MetadataFile::Metadata(existing)) => existing.audio_tracks,
            _ => vec![],
        };
        let metadata = GameMetadata { audio_tracks, ..metadata };
        match &result {
            Some(tft) => match tft.placement {
                Some(placement) => set_last_result(format!("順位を取得しました（{placement}位）")),
                None => set_last_result(String::from("試合データは取れましたが、順位はありませんでした")),
            },
            None => set_last_result(String::from("録画は保存しましたが、順位は取得できませんでした")),
        }
        if let Err(e) = action::save_recording_metadata(&video, &MetadataFile::Metadata(metadata)) {
            log::error!("tft: failed to save metadata: {e}");
        }
        if let Some(name) = video.file_name() {
            _ = app_handle.send_event(AppEvent::MetadataChanged {
                payload: vec![name.to_string_lossy().into_owned()],
            });
        }
        let app = app_handle.clone();
        _ = async_runtime::spawn_blocking(move || crate::postprocess::after_game(&app, &video)).await;
    });
}

async fn collect_result(active: &Active) -> Option<TftResult> {
    let lcu = client(active.credentials.as_ref()?);
    let puuid = lcu
        .get::<Value>("/lol-summoner/v1/current-summoner")
        .await
        .ok()
        .and_then(|s| s.get("puuid").and_then(Value::as_str).map(str::to_owned));
    for _ in 0..25 {
        if let Ok(eog) = lcu.get::<Value>("/lol-end-of-game/v1/tft-eog-stats").await {
            let id = active.game_id.or_else(|| eog.get("gameId").and_then(Value::as_i64));
            if let Some((tft, _)) = id.and_then(|id| crate::recorder::tft_from_eog(&eog, id)) {
                return Some(tft);
            }
        }
        if let (Some(puuid), Some(id)) = (&puuid, active.game_id) {
            let path = format!("/lol-match-history/v1/products/tft/{puuid}/matches?begin=0&count=10");
            if let Ok(history) = lcu.get::<Value>(path).await {
                if let Some((tft, _)) = crate::recorder::tft_from_history(&history, id, puuid) {
                    return Some(tft);
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    None
}

async fn build_metadata(active: &Active, result: Option<&TftResult>) -> GameMetadata {
    let player = match &active.credentials {
        Some(credentials) => client(credentials).get::<Player>("/lol-summoner/v1/current-summoner").await.ok(),
        None => None,
    }
    .unwrap_or(Player {
        game_name: String::new(),
        tag_line: String::new(),
        summoner_id: None,
    });
    let queue = queue_from(active.queue.as_ref());
    let tft = result.cloned().unwrap_or_default();
    GameMetadata {
        favorite: false,
        match_id: MatchId {
            game_id: active.game_id.unwrap_or(0),
            platform_id: String::new(),
        },
        ingame_time_rec_start_offset: 0.0,
        highlights: active.marks.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        audio_tracks: vec![],
        queue,
        player,
        champion_name: String::from("TFT"),
        champion_id: None,
        stats: crate::recorder::tft_stats(&tft),
        participant_id: 0,
        events: vec![],
        tft: Some(tft),
    }
}

pub fn queue_from(queue: Option<&Value>) -> Queue {
    let id = queue.and_then(|q| q.get("id")).and_then(Value::as_i64).unwrap_or(0);
    let name = queue
        .and_then(|q| {
            ["description", "name", "shortName"]
                .iter()
                .find_map(|key| q.get(*key).and_then(Value::as_str).filter(|s| !s.is_empty()))
        })
        .unwrap_or("TFT")
        .to_string();
    let is_ranked = queue
        .and_then(|q| q.get("isRanked"))
        .and_then(Value::as_bool)
        .unwrap_or(id == 1100);
    Queue { id, name, is_ranked }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{credentials_from_args, decode_base64, describe, find_game_status, presence_status, game_id_of, is_in_game, lockfile_near, phase_of, queue_from};

    #[test]
    fn reads_connection_flags() {
        let (credentials, flags) = credentials_from_args(["\"C:/TFT/TFTClient.exe\" --app-port=51234 --remoting-auth-token=abc --riotclient-app-port=1"]);
        let credentials = credentials.unwrap();
        assert_eq!(credentials.port, 51234);
        assert_eq!(credentials.token, "abc");
        assert_eq!(flags, vec!["--app-port", "--remoting-auth-token", "--riotclient-app-port"]);
        let (none, flags) = credentials_from_args(["--locale=ja_JP"]);
        assert!(none.is_none());
        assert!(flags.is_empty());
    }

    #[test]
    fn reads_private_presence() {
        assert_eq!(decode_base64("eyJhIjoxfQ==").unwrap(), br#"{"a":1}"#.to_vec());
        let presence = json!({ "product": "tft", "private": "eyJnYW1lU3RhdHVzIjoiaW5HYW1lIn0=" });
        assert_eq!(presence_status(&presence).as_deref(), Some("inGame"));
    }

    #[test]
    fn hides_secrets_when_describing() {
        let text = describe(&json!({ "phase": "Gameplay", "launchConfiguration": { "arguments": ["--remoting-auth-token=x"] }, "authToken": "x", "version": 3 }));
        assert!(text.contains("phase=Gameplay"));
        assert!(text.contains("version=3"));
        assert!(!text.contains("auth"));
        assert!(!text.contains("launchConfiguration"));
    }

    #[test]
    fn finds_game_status_anywhere() {
        let me = json!({ "product": "tft", "lol": { "gameStatus": "inGame" } });
        assert_eq!(find_game_status(&me).as_deref(), Some("inGame"));
        assert_eq!(find_game_status(&json!({ "product": "tft" })), None);
    }

    #[test]
    fn reads_the_game_phase() {
        let session = json!({ "phase": "InProgress", "gameData": { "gameId": 42, "queue": { "id": 1100, "description": "Ranked TFT", "isRanked": true } } });
        assert_eq!(phase_of(&session).as_deref(), Some("InProgress"));
        assert_eq!(game_id_of(&session), Some(42));
        assert!(is_in_game(Some("InProgress")));
        assert!(is_in_game(Some("GameStart")));
        assert!(!is_in_game(Some("Lobby")));
        assert!(!is_in_game(Some("EndOfGame")));
        assert!(!is_in_game(None));
        assert_eq!(game_id_of(&json!({ "phase": "Lobby", "gameData": { "gameId": 0 } })), None);
    }

    #[test]
    fn reads_the_queue() {
        let queue = json!({ "id": 1100, "description": "Ranked TFT", "isRanked": true });
        let parsed = queue_from(Some(&queue));
        assert_eq!(parsed.id, 1100);
        assert_eq!(parsed.name, "Ranked TFT");
        assert!(parsed.is_ranked);
        let empty = queue_from(None);
        assert_eq!(empty.id, 0);
        assert_eq!(empty.name, "TFT");
    }

    #[test]
    fn finds_the_lockfile_above_the_game() {
        let root = std::env::temp_dir().join(format!("tft-lock-{}", std::process::id()));
        let exe_dir = root.join("TFTClient").join("Binaries").join("Win64");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::write(root.join("lockfile"), "TFTClient:1:2:3:https").unwrap();
        let found = lockfile_near(&exe_dir.join("TFTClient-Win64-Shipping.exe"));
        assert_eq!(found, Some(root.join("lockfile")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::RwLock;
use std::{fmt, fs};

use anyhow::Result;
use libobs_recorder::settings::{AudioSource, CaptureMethod, Framerate, StdResolution};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use tauri::{async_runtime, AppHandle, Manager};

use crate::app::{AppEvent, AppManager, EventManager, RecordingManager};
use crate::filewatcher;

#[derive(Debug)]
pub struct SettingsFile(PathBuf);

impl SettingsFile {
    pub fn new(pathbuf: PathBuf) -> Self {
        Self(pathbuf)
    }

    pub fn get(&self) -> &Path {
        self.0.as_path()
    }
}

#[derive(Debug)]
pub struct SettingsWrapper(RwLock<Settings>);

impl Display for SettingsWrapper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_fmt(format_args!("{:?}", self.0.read().unwrap()))
    }
}

impl SettingsWrapper {
    pub fn new_from_file(settings_file: &Path) -> Result<Self> {
        let json = fs::read_to_string(settings_file)?;
        let settings = serde_json::from_str::<Settings>(json.as_str()).unwrap_or_default();
        Ok(Self(RwLock::new(settings)))
    }

    pub fn load_from_file(&self, settings_file: &Path, app_handle: &AppHandle) {
        let Ok(json) = fs::read_to_string(settings_file) else {
            return;
        };
        let mut settings = serde_json::from_str::<Settings>(json.as_str()).unwrap_or_default();
        Self::resolve_recordings_folder(&mut settings, app_handle);

        *self.0.write().unwrap() = settings;
        self.write_to_file(settings_file);
    }

    fn resolve_recordings_folder(settings: &mut Settings, app_handle: &AppHandle) {
        if settings.recordings_folder.is_relative() {
            settings.recordings_folder = app_handle
                .path()
                .video_dir()
                .expect("video_dir doesn't exist")
                .join(&settings.recordings_folder);
        }
        if fs::create_dir_all(settings.recordings_folder.as_path()).is_err() {
            log::error!("unable to create recordings_folder");
        }
    }

    pub fn write_to_file(&self, settings_path: &Path) {
        let json = serde_json::to_string_pretty(&*self.0.read().unwrap()).unwrap();
        if let Err(e) = fs::write(settings_path, json) {
            log::error!("failed to write settings.json: {e}");
        }
    }

    pub fn snapshot(&self) -> Settings {
        self.0.read().unwrap().clone()
    }

    pub fn update(&self, app_handle: &AppHandle, mut settings: Settings) {
        let old = self.snapshot();
        Self::resolve_recordings_folder(&mut settings, app_handle);
        *self.0.write().unwrap() = settings;
        self.write_to_file(app_handle.state::<SettingsFile>().get());
        log::info!("Settings updated: {:?}", self.0.read().unwrap());
        self.apply_changes(app_handle, &old);
    }

    pub fn let_user_edit_settings(app_handle: &AppHandle) {
        let app_handle = app_handle.clone();

        async_runtime::spawn_blocking(move || {
            let settings_file = app_handle.state::<SettingsFile>();
            let settings_file = settings_file.get();

            if SettingsWrapper::ensure_settings_exist(settings_file) {
                let settings = app_handle.state::<SettingsWrapper>();
                let old = settings.snapshot();

                if let Err(e) = Command::new("notepad").arg(settings_file).status() {
                    log::error!("failed to start text editor: {e}");
                    return;
                }

                settings.load_from_file(settings_file, &app_handle);
                log::info!("Settings updated: {:?}", settings.inner());
                settings.apply_changes(&app_handle, &old);
            }
        });
    }

    fn apply_changes(&self, app_handle: &AppHandle, old: &Settings) {
        app_handle.sync_autostart();

        if old.debug_log != self.debug_log() {
            if self.debug_log() {
                if app_handle.add_log_plugin().is_err() {
                    app_handle.remove_log_plugin();
                    _ = app_handle.add_log_plugin();
                }
            } else {
                app_handle.remove_log_plugin();
            }
        }

        let recordings_path = self.get_recordings_path();
        if recordings_path != old.recordings_folder {
            filewatcher::replace(app_handle, &recordings_path);
            if let Err(e) = app_handle.send_event(AppEvent::RecordingsChanged { payload: () }) {
                log::error!("failed to emit 'recordings_changed' event: {e}");
            }
        }

        if self.get_marker_flags() != old.marker_flags {
            if let Err(e) = app_handle.send_event(AppEvent::MarkerflagsChanged { payload: () }) {
                log::error!("failed to emit 'markerflags_changed' event: {e}");
            }
        }

        if self.hightlight_hotkey() != old.hightlight_hotkey {
            app_handle.update_hightlight_hotkey();
        }

        let status_hotkey = self.status_hotkey();
        if status_hotkey != old.status_hotkey {
            crate::status_overlay::set_hotkey(app_handle, status_hotkey.as_deref());
        }

        app_handle.cleanup_recordings();
    }

    pub fn get_recordings_path(&self) -> PathBuf {
        self.0.read().unwrap().recordings_folder.clone()
    }

    pub fn get_filename_format(&self) -> String {
        self.0.read().unwrap().filename_format.clone()
    }

    pub fn get_encoding_quality(&self) -> u32 {
        self.0.read().unwrap().encoding_quality
    }

    pub fn get_output_resolution(&self) -> Option<StdResolution> {
        self.0.read().unwrap().output_resolution
    }

    pub fn get_framerate(&self) -> Framerate {
        self.0.read().unwrap().framerate
    }

    pub fn get_audio_source(&self) -> AudioSource {
        self.0.read().unwrap().record_audio
    }

    pub fn check_for_updates_enabled(&self) -> bool {
        self.0.read().unwrap().check_for_updates
    }

    pub fn get_marker_flags(&self) -> MarkerFlags {
        self.0.read().unwrap().marker_flags.clone()
    }

    pub fn set_marker_flags(&self, marker_flags: MarkerFlags) {
        self.0.write().unwrap().marker_flags = marker_flags;
    }

    pub fn only_record_ranked(&self) -> bool {
        self.0.read().unwrap().only_record_ranked
    }

    pub fn autostart(&self) -> bool {
        self.0.read().unwrap().autostart
    }

    pub fn run_as_admin(&self) -> bool {
        self.0.read().unwrap().run_as_admin
    }

    pub fn trash_days(&self) -> u64 {
        self.0.read().unwrap().trash_days
    }

    pub fn max_recording_age(&self) -> Option<u64> {
        self.0.read().unwrap().max_recording_age_days
    }

    pub fn max_recordings_size(&self) -> Option<u64> {
        self.0.read().unwrap().max_recordings_size_gb
    }

    pub fn debug_log(&self) -> bool {
        self.0.read().unwrap().debug_log || std::env::args().any(|e| e == "-d" || e == "--debug")
    }

    pub fn confirm_delete(&self) -> bool {
        self.0.read().unwrap().confirm_delete
    }

    pub fn set_confirm_delete(&self, confirm_delete: bool) {
        self.0.write().unwrap().confirm_delete = confirm_delete;
    }

    pub fn hightlight_hotkey(&self) -> Option<String> {
        self.0.read().unwrap().hightlight_hotkey.clone()
    }

    pub fn status_hotkey(&self) -> Option<String> {
        self.0.read().unwrap().status_hotkey.clone()
    }

    pub fn record_game_audio(&self) -> bool {
        self.0.read().unwrap().record_game_audio
    }

    pub fn record_microphone(&self) -> bool {
        self.0.read().unwrap().record_microphone
    }

    pub fn record_applications(&self) -> Vec<String> {
        self.0.read().unwrap().record_applications.clone()
    }

    pub fn capture_method(&self) -> CaptureMethod {
        self.0.read().unwrap().capture_method
    }

    pub fn auto_highlight(&self) -> bool {
        self.0.read().unwrap().auto_highlight
    }

    pub fn highlight_options(&self) -> HighlightOptions {
        let settings = self.0.read().unwrap();
        HighlightOptions {
            before_secs: settings.highlight_before_secs as f64,
            after_secs: settings.highlight_after_secs as f64,
            kills: settings.highlight_kills,
            assists: settings.highlight_assists,
            deaths: settings.highlight_deaths,
            objectives: settings.highlight_objectives,
        }
    }

    pub fn ensure_settings_exist(settings_file: &Path) -> bool {
        if !settings_file.is_file() {
            // get directory of settings file
            let Some(parent) = settings_file.parent() else {
                return false;
            };
            // create the whole settings_file to the directory
            let Ok(_) = fs::create_dir_all(parent) else {
                return false;
            };
            // create the settings file with the default settings json
            let Ok(_) = fs::write(settings_file, include_str!("../../default-settings.json")) else {
                return false;
            };
        }
        true
    }
}

#[cfg_attr(test, derive(specta::Type))]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    marker_flags: MarkerFlags,
    check_for_updates: bool,
    debug_log: bool,
    recordings_folder: PathBuf,
    filename_format: String,
    encoding_quality: u32,
    output_resolution: Option<StdResolution>,
    framerate: Framerate,
    record_audio: AudioSource,
    only_record_ranked: bool,
    autostart: bool,
    run_as_admin: bool,
    trash_days: u64,
    max_recording_age_days: Option<u64>,
    max_recordings_size_gb: Option<u64>,
    confirm_delete: bool,
    hightlight_hotkey: Option<String>,
    status_hotkey: Option<String>,
    record_game_audio: bool,
    record_microphone: bool,
    record_applications: Vec<String>,
    capture_method: CaptureMethod,
    auto_highlight: bool,
    highlight_before_secs: u32,
    highlight_after_secs: u32,
    highlight_kills: bool,
    highlight_assists: bool,
    highlight_deaths: bool,
    highlight_objectives: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct HighlightOptions {
    pub before_secs: f64,
    pub after_secs: f64,
    pub kills: bool,
    pub assists: bool,
    pub deaths: bool,
    pub objectives: bool,
}

const DEFAULT_UPDATE_CHECK: bool = true;
const DEFAULT_DEBUG_LOG: bool = false;
const DEFAULT_ENCODING_QUALITY: u32 = 25;
const DEFAULT_RECORD_AUDIO: AudioSource = AudioSource::APPLICATION;
const DEFAULT_ONLY_RECORD_RANKED: bool = false;
const DEFAULT_AUTOSTART: bool = false;
const DEFAULT_MAX_RECORDING_AGE_DAYS: Option<u64> = None;
const DEFAULT_MAX_RECORDINGS_SIZE_GB: Option<u64> = None;
const DEFAULT_CONFIRM_DELETE: bool = true;
const DEFAULT_HIGHLIGHT_BEFORE_SECS: u32 = 5;
const DEFAULT_HIGHLIGHT_AFTER_SECS: u32 = 3;

#[inline]
fn default_recordings_folder() -> PathBuf {
    PathBuf::from("league_recordings")
}

#[inline]
fn default_filename_format() -> String {
    String::from("%Y-%m-%d_%H-%M.mp4")
}

#[inline]
fn default_status_hotkey() -> Option<String> {
    Some(String::from("alt+x"))
}

#[inline]
fn default_record_applications() -> Vec<String> {
    vec![String::from("brave.exe"), String::from("Discord.exe")]
}

#[inline]
fn default_framerate() -> Framerate {
    Framerate::new(30, 1)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            check_for_updates: DEFAULT_UPDATE_CHECK,
            marker_flags: MarkerFlags::default(),
            debug_log: DEFAULT_DEBUG_LOG,
            recordings_folder: default_recordings_folder(),
            filename_format: default_filename_format(),
            encoding_quality: DEFAULT_ENCODING_QUALITY,
            output_resolution: None,
            framerate: default_framerate(),
            record_audio: DEFAULT_RECORD_AUDIO,
            only_record_ranked: DEFAULT_ONLY_RECORD_RANKED,
            autostart: DEFAULT_AUTOSTART,
            run_as_admin: true,
            trash_days: 30,
            max_recording_age_days: DEFAULT_MAX_RECORDING_AGE_DAYS,
            max_recordings_size_gb: DEFAULT_MAX_RECORDINGS_SIZE_GB,
            confirm_delete: DEFAULT_CONFIRM_DELETE,
            hightlight_hotkey: None,
            status_hotkey: default_status_hotkey(),
            record_game_audio: true,
            record_microphone: true,
            record_applications: default_record_applications(),
            capture_method: CaptureMethod::Window,
            auto_highlight: true,
            highlight_before_secs: DEFAULT_HIGHLIGHT_BEFORE_SECS,
            highlight_after_secs: DEFAULT_HIGHLIGHT_AFTER_SECS,
            highlight_kills: true,
            highlight_assists: true,
            highlight_deaths: false,
            highlight_objectives: false,
        }
    }
}

// custom deserializer that uses default values on deserialization errors instead of failing
impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct SettingsVisitor;
        impl<'de> Visitor<'de> for SettingsVisitor {
            type Value = Settings;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("struct Settings")
            }

            fn visit_map<V>(self, mut map: V) -> Result<Settings, V::Error>
            where
                V: MapAccess<'de>,
            {
                let mut settings = Settings::default();

                while let Some(key) = map.next_key()? {
                    match key {
                        "checkForUpdates" => {
                            settings.check_for_updates = map.next_value().unwrap_or(DEFAULT_UPDATE_CHECK);
                        }
                        "markerFlags" => {
                            settings.marker_flags = map.next_value().unwrap_or_default();
                        }
                        "debugLog" => settings.debug_log = map.next_value().unwrap_or(DEFAULT_DEBUG_LOG),
                        "recordingsFolder" => {
                            settings.recordings_folder =
                                map.next_value().unwrap_or_else(|_| default_recordings_folder());
                        }
                        "filenameFormat" => {
                            settings.filename_format = map.next_value().unwrap_or_else(|_| default_filename_format());
                        }
                        "encodingQuality" => {
                            settings.encoding_quality = map.next_value().unwrap_or(DEFAULT_ENCODING_QUALITY);
                        }
                        "outputResolution" => {
                            settings.output_resolution = map.next_value().unwrap_or(None);
                        }
                        "framerate" => {
                            settings.framerate = map.next_value().unwrap_or_else(|_| default_framerate());
                        }
                        "recordAudio" => {
                            settings.record_audio = map.next_value().unwrap_or(DEFAULT_RECORD_AUDIO);
                        }
                        "onlyRecordRanked" => {
                            settings.only_record_ranked = map.next_value().unwrap_or(DEFAULT_ONLY_RECORD_RANKED);
                        }
                        "autostart" => {
                            settings.autostart = map.next_value().unwrap_or(DEFAULT_AUTOSTART);
                        }
                        "maxRecordingAgeDays" => {
                            settings.max_recording_age_days =
                                map.next_value().unwrap_or(DEFAULT_MAX_RECORDING_AGE_DAYS);
                        }
                        "maxRecordingsSizeGb" => {
                            settings.max_recordings_size_gb =
                                map.next_value().unwrap_or(DEFAULT_MAX_RECORDINGS_SIZE_GB);
                        }
                        "confirmDelete" => {
                            settings.confirm_delete = map.next_value().unwrap_or(DEFAULT_CONFIRM_DELETE);
                        }
                        "hightlightHotkey" => {
                            settings.hightlight_hotkey = map.next_value().ok();
                        }
                        "recordGameAudio" => settings.record_game_audio = map.next_value().unwrap_or(true),
                        "recordMicrophone" => settings.record_microphone = map.next_value().unwrap_or(true),
                        "recordApplications" => {
                            settings.record_applications =
                                map.next_value().unwrap_or_else(|_| default_record_applications());
                        }
                        "captureMethod" => {
                            settings.capture_method = map.next_value().unwrap_or(CaptureMethod::Window);
                        }
                        "autoHighlight" => settings.auto_highlight = map.next_value().unwrap_or(true),
                        "highlightBeforeSecs" => {
                            settings.highlight_before_secs =
                                map.next_value().unwrap_or(DEFAULT_HIGHLIGHT_BEFORE_SECS).min(60);
                        }
                        "highlightAfterSecs" => {
                            settings.highlight_after_secs =
                                map.next_value().unwrap_or(DEFAULT_HIGHLIGHT_AFTER_SECS).min(60);
                        }
                        "highlightKills" => settings.highlight_kills = map.next_value().unwrap_or(true),
                        "highlightAssists" => settings.highlight_assists = map.next_value().unwrap_or(true),
                        "highlightDeaths" => settings.highlight_deaths = map.next_value().unwrap_or(false),
                        "highlightObjectives" => settings.highlight_objectives = map.next_value().unwrap_or(false),
                        "runAsAdmin" => settings.run_as_admin = map.next_value().unwrap_or(true),
                        "trashDays" => settings.trash_days = map.next_value().unwrap_or(30).clamp(1, 365),
                        "statusHotkey" => {
                            settings.status_hotkey = map.next_value().unwrap_or_else(|_| default_status_hotkey());
                        }
                        _ => { /* ignored */ }
                    }
                }

                Ok(settings)
            }
        }

        deserializer.deserialize_map(SettingsVisitor)
    }
}

#[cfg_attr(test, derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkerFlags {
    kill: bool,
    death: bool,
    assist: bool,
    structure: bool,
    dragon: bool,
    herald: bool,
    atakhan: bool,
    baron: bool,
}

// Infallible
// custom deserializer that uses default values on deserialization errors instead of failing
impl<'de> Deserialize<'de> for MarkerFlags {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct MarkerFlagsVisitor;
        impl<'de> Visitor<'de> for MarkerFlagsVisitor {
            type Value = MarkerFlags;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("struct MarkerFlags")
            }

            fn visit_map<V>(self, mut map: V) -> Result<MarkerFlags, V::Error>
            where
                V: MapAccess<'de>,
            {
                let mut marker_flags = MarkerFlags::default();

                while let Some(key) = map.next_key()? {
                    match key {
                        "kill" => {
                            marker_flags.kill = map.next_value().unwrap_or(true);
                        }
                        "death" => {
                            marker_flags.death = map.next_value().unwrap_or(true);
                        }
                        "assist" => {
                            marker_flags.assist = map.next_value().unwrap_or(true);
                        }
                        "structure" => {
                            marker_flags.structure = map.next_value().unwrap_or(true);
                        }
                        "dragon" => {
                            marker_flags.dragon = map.next_value().unwrap_or(true);
                        }
                        "herald" => {
                            marker_flags.herald = map.next_value().unwrap_or(true);
                        }
                        "atakhan" => {
                            marker_flags.atakhan = map.next_value().unwrap_or(true);
                        }
                        "baron" => {
                            marker_flags.baron = map.next_value().unwrap_or(true);
                        }
                        _ => { /* ignored */ }
                    }
                }

                Ok(marker_flags)
            }
        }

        deserializer.deserialize_map(MarkerFlagsVisitor)
    }
}

impl Default for MarkerFlags {
    fn default() -> Self {
        MarkerFlags {
            kill: true,
            death: true,
            assist: true,
            structure: true,
            atakhan: true,
            dragon: true,
            herald: true,
            baron: true,
        }
    }
}

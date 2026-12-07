pub const APP_NAME: &str = "LoL Recorder";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

// see tauri.conf.json for tray_id
pub const TRAY_ID: &str = "mainTray";

pub const MINIMIZED_ARG: &str = "--minimized";

pub const EXIT_SUCCESS: i32 = 0;

pub mod menu_item {
    pub const RECORDING: &str = "recording";
    pub const SETTINGS: &str = "settings";
    pub const OPEN: &str = "open";
    pub const QUIT: &str = "quit";
}

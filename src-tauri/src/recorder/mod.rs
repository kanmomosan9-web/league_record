mod data;
mod game_listener;
mod highlight_task;
mod league_recorder;
mod metadata;
mod recording_task;
#[cfg(target_os = "windows")]
mod window;

pub use data::*;
pub use league_recorder::LeagueRecorder;
pub use metadata::{process_data, tft_from_eog, tft_from_history, tft_stats};
pub use recording_task::RecordingTask;
#[cfg(target_os = "windows")]
pub use window::{get_lol_window, get_window_size, WINDOW_CLASS, WINDOW_PROCESS, WINDOW_TITLE};

pub static STOP_GAME_RECORDING: tokio::sync::Notify = tokio::sync::Notify::const_new();

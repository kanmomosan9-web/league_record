// 'windows_subsystem = "windows/console"' decides if the executable should launch in a console window or not
// but only add this for release builds (debug_assertions disabled)
// gets ignored on all other targets
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod commands;
mod constants;
mod elevation;
mod filewatcher;
mod generate_bindings;
mod manual;
mod names;
mod postprocess;
mod recorder;
mod reveal;
mod state;
mod status_overlay;
mod tft;
mod trash;
mod util;

fn main() {
    use app::{AppManager, AppWindow, WindowManager};
    use state::{CurrentlyRecording, Shutdown, TrayState, WindowState};
    use tauri::Manager;

    if elevation::relaunch_if_needed() {
        return;
    }

    #[cfg(feature = "tokio-console")]
    console_subscriber::init();

    std::panic::set_hook(Box::new(|info| write_crash_log(&info.to_string())));

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![constants::MINIMIZED_ARG]),
        ))
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            app.open_window(AppWindow::Main)
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(status_overlay::plugin())
        .manage(WindowState::default())
        .manage(CurrentlyRecording::default())
        .manage(TrayState::default())
        .manage(Shutdown::default())
        .invoke_handler(tauri::generate_handler![
            commands::get_marker_flags,
            commands::set_marker_flags,
            commands::get_recordings_path,
            commands::get_recordings_size,
            commands::get_recordings_list,
            commands::open_recordings_folder,
            commands::delete_video,
            commands::rename_video,
            commands::get_metadata,
            commands::toggle_favorite,
            commands::confirm_delete,
            commands::disable_confirm_delete,
            commands::get_settings,
            commands::set_settings,
            commands::get_audio_tracks,
            commands::get_highlight,
            commands::create_highlight,
            commands::show_in_folder,
            commands::is_recording,
            commands::check_black_video,
            commands::export_video,
            commands::get_thumbnail,
            commands::get_recording_status,
            commands::get_capture_targets,
            commands::overlay_release_focus,
            commands::start_recording,
            commands::stop_recording,
            commands::toggle_recording,
            commands::get_trash,
            commands::restore_from_trash,
            commands::delete_from_trash,
            commands::empty_trash,
            commands::compress_for_discord,
            commands::get_tft_status
        ])
        .setup(|app| {
            app.app_handle().setup().map_err(Box::<dyn std::error::Error>::from)?;
            tft::spawn(app.app_handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!());

    match app {
        Ok(app) => app.run(app::process_app_event),
        Err(e) => {
            println!("error starting LoL Recorder: {e:?}");
            log::error!("error starting LoL Recorder: {e:?}");
            write_crash_log(&format!("error starting LoL Recorder: {e:?}"));
        }
    }
}

fn write_crash_log(message: &str) {
    use std::io::Write;

    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let folder = std::path::PathBuf::from(appdata).join("io.github.kanmomosan9.lolrecorder");
    _ = std::fs::create_dir_all(&folder);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("crash.log"))
    {
        _ = writeln!(file, "[{}] {message}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

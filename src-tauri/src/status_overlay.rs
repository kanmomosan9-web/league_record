use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::plugin::TauriPlugin;
use tauri::{async_runtime, AppHandle, Emitter, EventTarget, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

const LABEL: &str = "status";
const SHOW_FOR: Duration = Duration::from_secs(3);

static RECORDING_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static STATUS_SHORTCUT: Mutex<Option<Shortcut>> = Mutex::new(None);
static MARKER_SHORTCUT: Mutex<Option<Shortcut>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn set_recording(recording: bool) {
    *RECORDING_SINCE.lock().unwrap() = recording.then(Instant::now);
}

pub fn plugin() -> TauriPlugin<Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app_handle, shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let is_status = STATUS_SHORTCUT.lock().unwrap().as_ref() == Some(shortcut);
            let is_marker = MARKER_SHORTCUT.lock().unwrap().as_ref() == Some(shortcut);
            if is_marker {
                let recording = RECORDING_SINCE.lock().unwrap().is_some();
                if recording {
                    let _ = app_handle.emit_to(EventTarget::App, "shortcut-event", "");
                }
                show(app_handle, true);
            } else if is_status {
                show(app_handle, false);
            }
        })
        .build()
}

pub fn set_hotkey(app_handle: &AppHandle, chord: Option<&str>) {
    replace(app_handle, &STATUS_SHORTCUT, chord);
}

pub fn set_marker_hotkey(app_handle: &AppHandle, chord: Option<&str>) {
    replace(app_handle, &MARKER_SHORTCUT, chord);
}

fn replace(app_handle: &AppHandle, slot: &Mutex<Option<Shortcut>>, chord: Option<&str>) {
    let shortcuts = app_handle.global_shortcut();
    let mut current = slot.lock().unwrap();
    if let Some(old) = current.take() {
        if let Err(e) = shortcuts.unregister(old) {
            log::warn!("failed to unregister shortcut: {e}");
        }
    }
    let Some(chord) = chord else { return };
    match chord.parse::<Shortcut>() {
        Ok(shortcut) => match shortcuts.register(shortcut.clone()) {
            Ok(()) => *current = Some(shortcut),
            Err(e) => log::error!("failed to register shortcut {chord}: {e}"),
        },
        Err(e) => log::warn!("invalid shortcut {chord}: {e}"),
    }
}

fn status_text(marked: bool) -> (String, bool) {
    match *RECORDING_SINCE.lock().unwrap() {
        Some(_) if marked => (String::from("印を付けました"), true),
        Some(since) => {
            let secs = since.elapsed().as_secs();
            let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
            let time = if h > 0 {
                format!("{h}:{m:02}:{s:02}")
            } else {
                format!("{m}:{s:02}")
            };
            (format!("REC  {time}"), true)
        }
        None => (String::from("録画していません"), false),
    }
}

fn foreground_monitor() -> Option<(i32, i32, i32, f64)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    unsafe {
        let foreground = GetForegroundWindow();
        let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let dpi = GetDpiForWindow(foreground);
        let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
        Some((info.rcMonitor.right, info.rcMonitor.top, info.rcMonitor.left, scale))
    }
}

fn show(app_handle: &AppHandle, marked: bool) {
    let (text, recording) = status_text(marked);
    let payload = serde_json::json!({ "text": text, "recording": recording }).to_string();
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app_handle = app_handle.clone();

    async_runtime::spawn(async move {
        if let Some(window) = app_handle.get_webview_window(LABEL) {
            _ = window.eval(format!("window.__setStatus && window.__setStatus({payload})"));
        } else {
            let (right, top, left, scale) = foreground_monitor().unwrap_or((1920, 0, 0, 1.0));
            let width = (240.0 * scale).round() as u32;
            let height = (52.0 * scale).round() as u32;
            let x = (right - width as i32 - (24.0 * scale).round() as i32).max(left);
            let y = top + (24.0 * scale).round() as i32;

            let built = tauri::WebviewWindowBuilder::new(&app_handle, LABEL, WebviewUrl::App("overlay.html".into()))
                .initialization_script(format!("window.__STATUS__ = {payload};"))
                .title("LoL Recorder")
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .inner_size(f64::from(width) / scale, f64::from(height) / scale)
                .position(f64::from(x) / scale, f64::from(y) / scale)
                .focused(false)
                .visible(true)
                .build();
            match built {
                Ok(window) => {
                    _ = window.set_ignore_cursor_events(true);
                    _ = window.set_position(PhysicalPosition::new(x, y));
                    _ = window.set_size(PhysicalSize::new(width, height));
                }
                Err(e) => {
                    log::error!("failed to create status window: {e}");
                    return;
                }
            }
        }

        tokio::time::sleep(SHOW_FOR).await;
        if GENERATION.load(Ordering::SeqCst) == generation {
            if let Some(window) = app_handle.get_webview_window(LABEL) {
                _ = window.close();
            }
        }
    });
}

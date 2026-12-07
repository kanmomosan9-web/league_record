use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::plugin::TauriPlugin;
use tauri::{async_runtime, AppHandle, Emitter, EventTarget, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, Wry};

const LABEL: &str = "status";
const SHOW_FOR: Duration = Duration::from_secs(3);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

static RECORDING_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static STATUS_CHORD: Mutex<Option<Chord>> = Mutex::new(None);
static MARKER_CHORD: Mutex<Option<Chord>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    key: u16,
}

pub fn parse_chord(chord: &str) -> Option<Chord> {
    let mut parsed = Chord {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
        key: 0,
    };
    for part in chord.split('+').map(|part| part.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => parsed.ctrl = true,
            "alt" | "option" => parsed.alt = true,
            "shift" => parsed.shift = true,
            "win" | "super" | "meta" | "cmd" | "command" => parsed.win = true,
            key => {
                if parsed.key != 0 {
                    return None;
                }
                parsed.key = virtual_key(key)?;
            }
        }
    }
    (parsed.key != 0).then_some(parsed)
}

fn virtual_key(key: &str) -> Option<u16> {
    let key = key.strip_prefix("key").filter(|rest| rest.len() == 1).unwrap_or(key);
    let key = key.strip_prefix("digit").filter(|rest| rest.len() == 1).unwrap_or(key);
    let bytes = key.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0];
        return match c {
            b'a'..=b'z' => Some(u16::from(c.to_ascii_uppercase())),
            b'0'..=b'9' => Some(u16::from(c)),
            _ => None,
        };
    }
    if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&number).then(|| 0x70 + number - 1);
    }
    match key {
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "insert" => Some(0x2D),
        "delete" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" => Some(0x21),
        "pagedown" => Some(0x22),
        "pause" => Some(0x13),
        "printscreen" => Some(0x2C),
        _ => None,
    }
}

pub fn set_recording(recording: bool) {
    *RECORDING_SINCE.lock().unwrap() = recording.then(Instant::now);
}

pub fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::<Wry, ()>::new("status-overlay")
        .setup(|app_handle, _| {
            let app_handle = app_handle.clone();
            std::thread::Builder::new()
                .name(String::from("hotkeys"))
                .spawn(move || poll_hotkeys(&app_handle))?;
            Ok(())
        })
        .build()
}

pub fn set_hotkey(_app_handle: &AppHandle, chord: Option<&str>) {
    replace(&STATUS_CHORD, chord);
}

pub fn set_marker_hotkey(_app_handle: &AppHandle, chord: Option<&str>) {
    replace(&MARKER_CHORD, chord);
}

fn replace(slot: &Mutex<Option<Chord>>, chord: Option<&str>) {
    let parsed = chord.and_then(|chord| {
        let parsed = parse_chord(chord);
        if parsed.is_none() {
            log::warn!("invalid shortcut {chord}");
        }
        parsed
    });
    *slot.lock().unwrap() = parsed;
}

fn poll_hotkeys(app_handle: &AppHandle) {
    let mut status_was_down = false;
    let mut marker_was_down = false;
    loop {
        std::thread::sleep(POLL_INTERVAL);

        let status = *STATUS_CHORD.lock().unwrap();
        let marker = *MARKER_CHORD.lock().unwrap();

        let marker_down = marker.is_some_and(is_down);
        let status_down = !marker_down && status.is_some_and(is_down);

        if marker_down && !marker_was_down {
            let recording = RECORDING_SINCE.lock().unwrap().is_some();
            if recording {
                let _ = app_handle.emit_to(EventTarget::App, "shortcut-event", "");
            }
            show(app_handle, true);
        } else if status_down && !status_was_down {
            show(app_handle, false);
        }

        status_was_down = status_down;
        marker_was_down = marker_down;
    }
}

fn is_down(chord: Chord) -> bool {
    const VK_SHIFT: u16 = 0x10;
    const VK_CONTROL: u16 = 0x11;
    const VK_MENU: u16 = 0x12;
    const VK_LWIN: u16 = 0x5B;
    const VK_RWIN: u16 = 0x5C;

    key_down(chord.key)
        && key_down(VK_CONTROL) == chord.ctrl
        && key_down(VK_MENU) == chord.alt
        && key_down(VK_SHIFT) == chord.shift
        && (key_down(VK_LWIN) || key_down(VK_RWIN)) == chord.win
}

fn key_down(virtual_key: u16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(i32::from(virtual_key)) as u16 & 0x8000 != 0 }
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

#[cfg(test)]
mod tests {
    use super::{parse_chord, Chord};

    fn chord(ctrl: bool, alt: bool, shift: bool, win: bool, key: u16) -> Option<Chord> {
        Some(Chord {
            ctrl,
            alt,
            shift,
            win,
            key,
        })
    }

    #[test]
    fn parses_letters_digits_and_function_keys() {
        assert_eq!(parse_chord("alt+x"), chord(false, true, false, false, 0x58));
        assert_eq!(parse_chord("Ctrl + Shift + 5"), chord(true, false, true, false, 0x35));
        assert_eq!(parse_chord("f9"), chord(false, false, false, false, 0x78));
        assert_eq!(parse_chord("win+F24"), chord(false, false, false, true, 0x87));
        assert_eq!(parse_chord("alt+KeyX"), chord(false, true, false, false, 0x58));
    }

    #[test]
    fn rejects_invalid_chords() {
        assert_eq!(parse_chord(""), None);
        assert_eq!(parse_chord("alt"), None);
        assert_eq!(parse_chord("alt+x+y"), None);
        assert_eq!(parse_chord("f25"), None);
        assert_eq!(parse_chord("alt+?"), None);
    }
}

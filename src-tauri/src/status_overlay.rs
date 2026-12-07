use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, SelectObject, SetBkMode, SetTextColor,
    SetWindowRgn, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    FF_DONTCARE, FW_BOLD, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow, GetMessageW, KillTimer,
    PostThreadMessageW, RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow,
    TranslateMessage, HWND_TOPMOST, LWA_ALPHA, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_APP, WM_HOTKEY,
    WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const HOTKEY_ID: i32 = 1;
const TIMER_ID: usize = 1;
const SHOW_MS: u32 = 3000;
const WM_REREGISTER: u32 = WM_APP + 1;

static RECORDING_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static HOTKEY: Mutex<Option<(u32, u32)>> = Mutex::new(None);
static THREAD_ID: OnceLock<u32> = OnceLock::new();
static VIEW: Mutex<View> = Mutex::new(View { text: Vec::new(), recording: false, scale: 1.0 });

struct View {
    text: Vec<u16>,
    recording: bool,
    scale: f32,
}

pub fn set_recording(recording: bool) {
    *RECORDING_SINCE.lock().unwrap() = recording.then(Instant::now);
}

pub fn set_hotkey(chord: Option<&str>) {
    let parsed = chord.and_then(parse_chord);
    if chord.is_some() && parsed.is_none() {
        log::warn!("invalid status hotkey: {chord:?}");
    }
    *HOTKEY.lock().unwrap() = parsed;

    match THREAD_ID.get() {
        Some(thread_id) => unsafe {
            _ = PostThreadMessageW(*thread_id, WM_REREGISTER, WPARAM(0), LPARAM(0));
        },
        None => {
            std::thread::spawn(run);
        }
    }
}

fn parse_chord(chord: &str) -> Option<(u32, u32)> {
    let mut modifiers = 0;
    let mut key = None;
    for part in chord.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "alt" => modifiers |= MOD_ALT.0,
            "ctrl" | "control" => modifiers |= MOD_CONTROL.0,
            "shift" => modifiers |= MOD_SHIFT.0,
            "win" => modifiers |= MOD_WIN.0,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(virtual_key(other)?);
            }
        }
    }
    key.map(|key| (modifiers, key))
}

fn virtual_key(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    if bytes.len() == 1 && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Some(bytes[0].to_ascii_uppercase() as u32);
    }
    let number = name.strip_prefix('f')?.parse::<u32>().ok()?;
    (1..=24).contains(&number).then(|| 0x6F + number)
}

fn register_current_hotkey() {
    unsafe {
        _ = UnregisterHotKey(None, HOTKEY_ID);
        if let Some((modifiers, key)) = *HOTKEY.lock().unwrap() {
            if let Err(e) = RegisterHotKey(None, HOTKEY_ID, HOT_KEY_MODIFIERS(modifiers | MOD_NOREPEAT.0), key) {
                log::error!("failed to register status hotkey: {e}");
            }
        }
    }
}

fn run() {
    unsafe {
        _ = THREAD_ID.set(GetCurrentThreadId());

        let Ok(instance) = GetModuleHandleW(None) else { return };
        let class_name = w!("LoLRecorderStatus");
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&class);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("LoL Recorder"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        ) else {
            log::error!("failed to create status window");
            return;
        };
        _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);

        register_current_hotkey();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_ID => show(hwnd),
                WM_REREGISTER => register_current_hotkey(),
                _ => {
                    _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

fn format_elapsed(since: Instant) -> String {
    let secs = since.elapsed().as_secs();
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("REC  {h}:{m:02}:{s:02}")
    } else {
        format!("REC  {m}:{s:02}")
    }
}

unsafe fn show(hwnd: HWND) {
    let foreground = GetForegroundWindow();
    let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let dpi = GetDpiForWindow(foreground);
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };

    let recording = *RECORDING_SINCE.lock().unwrap();
    let text = match recording {
        Some(since) => format_elapsed(since),
        None => String::from("録画していません"),
    };
    {
        let mut view = VIEW.lock().unwrap();
        view.text = text.encode_utf16().collect();
        view.recording = recording.is_some();
        view.scale = scale;
    }

    let px = |v: f32| (v * scale).round() as i32;
    let (width, height) = (px(if recording.is_some() { 190.0 } else { 230.0 }), px(48.0));
    let x = info.rcMonitor.right - width - px(24.0);
    let y = info.rcMonitor.top + px(24.0);

    let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, px(14.0), px(14.0));
    SetWindowRgn(hwnd, Some(region), true);
    _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    _ = InvalidateRect(Some(hwnd), None, true);
    SetTimer(Some(hwnd), TIMER_ID, SHOW_MS, None);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rect = RECT::default();
    _ = GetClientRect(hwnd, &mut rect);

    let (text, recording, scale) = {
        let view = VIEW.lock().unwrap();
        (view.text.clone(), view.recording, view.scale)
    };
    let px = |v: f32| (v * scale).round() as i32;

    let background = CreateSolidBrush(COLORREF(0x00151110));
    FillRect(hdc, &rect, background);
    _ = DeleteObject(HGDIOBJ(background.0));

    let dot_color = if recording { COLORREF(0x005F5AFF) } else { COLORREF(0x00A1938B) };
    let dot = CreateSolidBrush(dot_color);
    let old_brush = SelectObject(hdc, HGDIOBJ(dot.0));
    let cy = rect.bottom / 2;
    let r = px(6.0);
    _ = Ellipse(hdc, px(18.0) - r, cy - r, px(18.0) + r, cy + r);
    SelectObject(hdc, old_brush);
    _ = DeleteObject(HGDIOBJ(dot.0));

    let font = CreateFontW(
        -px(19.0),
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        FF_DONTCARE.0 as u32,
        w!("Yu Gothic UI"),
    );
    let old_font = SelectObject(hdc, HGDIOBJ(font.0));
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, COLORREF(0x00EEE9E7));
    let mut text_rect = RECT { left: px(34.0), top: 0, right: rect.right - px(12.0), bottom: rect.bottom };
    let mut text = text;
    DrawTextW(hdc, &mut text, &mut text_rect, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    SelectObject(hdc, old_font);
    _ = DeleteObject(HGDIOBJ(font.0));

    _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ID => {
            _ = KillTimer(Some(hwnd), TIMER_ID);
            _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}


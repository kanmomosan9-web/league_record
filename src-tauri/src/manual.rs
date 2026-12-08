use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use libobs_recorder::settings::{Resolution, Window};
use libobs_recorder::Recorder;
use tauri::{AppHandle, Manager};

use crate::app::{action, AppEvent, EventManager, SystemTrayManager};
use crate::recorder::{get_lol_window, get_window_size, NoData, RecordingTask, WINDOW_CLASS, WINDOW_PROCESS, WINDOW_TITLE};
use crate::state::{CurrentlyRecording, SettingsWrapper};

struct Session {
    recorder: Recorder,
    output: PathBuf,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static LAST_TARGET: Mutex<Option<Target>> = Mutex::new(None);

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Target {
    Game,
    Monitor { id: String, name: String },
    Window { hwnd: isize, title: String },
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    id: String,
    name: String,
    width: i32,
    height: i32,
    primary: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    hwnd: isize,
    title: String,
    exe: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Targets {
    game_running: bool,
    monitors: Vec<MonitorInfo>,
    windows: Vec<WindowInfo>,
}

pub fn is_active() -> bool {
    SESSION.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub fn targets() -> Targets {
    Targets {
        game_running: get_lol_window().is_some(),
        monitors: monitors(),
        windows: windows(),
    }
}

pub fn default_target() -> Target {
    if get_lol_window().is_some() {
        return Target::Game;
    }
    if let Some((hwnd, title)) = find_window(crate::tft::GAME_EXE) {
        return Target::Window { hwnd, title };
    }
    if let Some(target) = LAST_TARGET.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return target;
    }
    let monitors = monitors();
    let monitor = monitors.iter().find(|monitor| monitor.primary).or(monitors.first());
    monitor.map_or(Target::Game, |monitor| Target::Monitor {
        id: monitor.id.clone(),
        name: monitor.name.clone(),
    })
}

fn escape_window_part(part: &str) -> String {
    part.replace('#', "#22").replace(':', "#3A")
}

fn file_label(target: &Target) -> String {
    let label = match target {
        Target::Game => String::from("League of Legends"),
        Target::Monitor { .. } => String::from("Desktop"),
        Target::Window { hwnd, .. } => window_exe(*hwnd)
            .map(|exe| exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_string())
            .unwrap_or_else(|| String::from("Window")),
    };
    let ascii: String = label.chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '-').collect();
    let trimmed = ascii.trim();
    if trimmed.is_empty() {
        String::from("Window")
    } else {
        trimmed.to_string()
    }
}

pub fn start(app_handle: &AppHandle, target: Target) -> Result<PathBuf> {
    start_titled(app_handle, target, None)
}

pub fn current_output() -> Option<PathBuf> {
    SESSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|session| session.output.clone())
}

pub fn start_titled(app_handle: &AppHandle, target: Target, title: Option<String>) -> Result<PathBuf> {
    if is_active() || app_handle.state::<CurrentlyRecording>().get().is_some() {
        bail!("already recording");
    }

    let settings = app_handle.state::<SettingsWrapper>();
    let (window, size, monitor_id, desktop) = match &target {
        Target::Game => {
            let hwnd = get_lol_window().context("League of Legends is not running")?;
            let size = get_window_size(hwnd).context("unable to get window size")?;
            let window = Window::new(WINDOW_TITLE, Some(WINDOW_CLASS.into()), Some(WINDOW_PROCESS.into()));
            (window, size, None, false)
        }
        Target::Monitor { id, .. } => {
            let monitor = monitors()
                .into_iter()
                .find(|monitor| &monitor.id == id)
                .context("monitor not found")?;
            let size = Resolution::new(monitor.width as u32, monitor.height as u32);
            (Window::new("", None, None), size, Some(id.clone()), true)
        }
        Target::Window { hwnd, .. } => {
            let handle = windows::Win32::Foundation::HWND(*hwnd as *mut core::ffi::c_void);
            let size = get_window_size(handle).context("window is closed or minimized")?;
            let title = window_title(*hwnd).context("window is closed")?;
            let class = window_class(*hwnd).unwrap_or_default();
            let exe = window_exe(*hwnd).unwrap_or_default();
            let window = Window::new(
                escape_window_part(&title),
                Some(escape_window_part(&class)),
                Some(escape_window_part(&exe)),
            );
            (window, size, None, true)
        }
    };

    let folder = settings.get_recordings_path();
    let title = title.unwrap_or_else(|| {
        format!(
            "Manual - {} - {}",
            file_label(&target),
            chrono::Local::now().format("%Y-%m-%d %H-%M-%S")
        )
    });
    let output = crate::postprocess::unique_video_path(&folder, &title);
    let tracks = RecordingTask::audio_tracks(&settings, desktop);
    let track_names = tracks.1.clone();

    let mut configured =
        RecordingTask::configure_recorder(app_handle, window, size, monitor_id, tracks, output.clone())?;
    if let Err(e) = configured.recorder.start_recording() {
        _ = configured.recorder.shutdown();
        bail!("failed to start recording: {e}");
    }

    let metadata = crate::recorder::MetadataFile::NoData(NoData {
        favorite: false,
        audio_tracks: track_names,
    });
    if let Err(e) = action::save_recording_metadata(&output, &metadata) {
        log::warn!("failed to save manual recording metadata: {e}");
    }

    app_handle.state::<CurrentlyRecording>().set(Some(output.clone()));
    app_handle.set_tray_menu_recording(true);
    *LAST_TARGET.lock().unwrap_or_else(|e| e.into_inner()) = Some(target);
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = Some(Session {
        recorder: configured.recorder,
        output: output.clone(),
    });
    Ok(output)
}

pub fn stop(app_handle: &AppHandle) -> Option<PathBuf> {
    let output = stop_without_postprocess(app_handle)?;
    let app = app_handle.clone();
    let video = output.clone();
    std::thread::spawn(move || crate::postprocess::after_game(&app, &video));
    Some(output)
}

pub fn stop_without_postprocess(app_handle: &AppHandle) -> Option<PathBuf> {
    let session = SESSION.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    let Session { mut recorder, output } = session;
    let stopped = recorder.stop_recording();
    let shutdown = recorder.shutdown();
    log::info!("manual recording stopped: stopped={stopped:?}, shutdown={shutdown:?}");

    app_handle.state::<CurrentlyRecording>().set(None);
    app_handle.set_tray_menu_recording(false);
    if let Err(e) = app_handle.send_event(AppEvent::RecordingsChanged { payload: () }) {
        log::error!("failed to send event: {e}");
    }
    Some(output)
}

pub fn find_window(exe: &str) -> Option<(isize, String)> {
    windows()
        .into_iter()
        .find(|window| window.exe.eq_ignore_ascii_case(exe))
        .map(|window| (window.hwnd, window.title))
}

fn monitors() -> Vec<MonitorInfo> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR, MONITORINFO,
        MONITORINFOEXW,
    };

    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    const MONITORINFOF_PRIMARY: u32 = 1;

    unsafe extern "system" fn callback(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) }.as_bool() {
            return BOOL(1);
        }
        let device = windows::core::PCWSTR(info.szDevice.as_ptr());

        let mut interface = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let mut friendly = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let has_interface =
            unsafe { EnumDisplayDevicesW(device, 0, &mut interface, EDD_GET_DEVICE_INTERFACE_NAME) }.as_bool();
        let has_friendly = unsafe { EnumDisplayDevicesW(device, 0, &mut friendly, 0) }.as_bool();
        if !has_interface {
            return BOOL(1);
        }

        let rect = info.monitorInfo.rcMonitor;
        let index = list.len() + 1;
        let name = if has_friendly {
            wide_to_string(&friendly.DeviceString)
        } else {
            String::new()
        };
        list.push(MonitorInfo {
            id: wide_to_string(&interface.DeviceID),
            name: if name.is_empty() { format!("モニター {index}") } else { name },
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
        BOOL(1)
    }

    let mut list: Vec<MonitorInfo> = Vec::new();
    unsafe {
        _ = EnumDisplayMonitors(None, None, Some(callback), LPARAM((&raw mut list) as isize));
    }
    list
}

fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

fn hwnd(handle: isize) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(handle as *mut core::ffi::c_void)
}

fn window_title(handle: isize) -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
    let length = unsafe { GetWindowTextLengthW(hwnd(handle)) };
    if length <= 0 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd(handle), &mut buffer) };
    (copied > 0).then(|| wide_to_string(&buffer))
}

fn window_class(handle: isize) -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buffer = [0u16; 256];
    let copied = unsafe { GetClassNameW(hwnd(handle), &mut buffer) };
    (copied > 0).then(|| wide_to_string(&buffer))
}

fn window_exe(handle: isize) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(handle), Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let result = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size) };
    unsafe {
        _ = CloseHandle(process);
    }
    result.ok()?;
    let path = String::from_utf16_lossy(&buffer[..size as usize]);
    path.rsplit(['\\', '/']).next().map(str::to_string)
}

fn windows() -> Vec<WindowInfo> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowLongW, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW,
    };

    unsafe extern "system" fn callback(window: HWND, data: LPARAM) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<isize>) };
        let visible = unsafe { IsWindowVisible(window) }.as_bool();
        let minimized = unsafe { IsIconic(window) }.as_bool();
        let owned = unsafe { GetWindow(window, GW_OWNER) }.is_ok_and(|owner| !owner.is_invalid());
        let tool = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 != 0;
        let mut cloaked = 0u32;
        let cloaked = unsafe {
            DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
        }
        .is_ok()
            && cloaked != 0;
        if visible && !minimized && !owned && !tool && !cloaked {
            list.push(window.0 as isize);
        }
        BOOL(1)
    }

    let mut handles: Vec<isize> = Vec::new();
    unsafe {
        _ = EnumWindows(Some(callback), LPARAM((&raw mut handles) as isize));
    }

    let own_pid = std::process::id();
    handles
        .into_iter()
        .filter(|handle| {
            let mut pid = 0u32;
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd(*handle), Some(&mut pid)) };
            pid != own_pid
        })
        .filter_map(|handle| {
            let title = window_title(handle)?;
            let exe = window_exe(handle).unwrap_or_default();
            if title.trim().is_empty() || exe.eq_ignore_ascii_case("explorer.exe") && title == "Program Manager" {
                return None;
            }
            Some(WindowInfo { hwnd: handle, title, exe })
        })
        .collect()
}

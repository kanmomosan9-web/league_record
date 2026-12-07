use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::constants::MINIMIZED_ARG;

const MANUAL_TASK: &str = "LoL Recorder";
const LOGON_TASK: &str = "LoL Recorder (PC起動時)";
const RELAUNCHED_ARG: &str = "--relaunched";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CONFIG_FOLDER: &str = "io.github.kanmomosan9.lolrecorder";

pub fn is_elevated() -> bool {
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

fn wanted() -> bool {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return true;
    };
    let file = PathBuf::from(appdata).join(CONFIG_FOLDER).join("settings.json");
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.get("runAsAdmin").and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

pub fn relaunch_if_needed() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == RELAUNCHED_ARG) {
        std::thread::sleep(Duration::from_millis(1500));
    }
    if is_elevated() || !wanted() {
        return false;
    }

    let minimized = args.iter().any(|arg| arg == MINIMIZED_ARG);
    if run_task(if minimized { LOGON_TASK } else { MANUAL_TASK }) {
        return true;
    }

    let parameters = if minimized {
        format!("{MINIMIZED_ARG} {RELAUNCHED_ARG}")
    } else {
        String::from(RELAUNCHED_ARG)
    };
    std::env::current_exe().is_ok_and(|exe| run_as_admin(&exe, &parameters))
}

fn schtasks() -> Command {
    let mut command = Command::new("schtasks");
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

fn run_task(name: &str) -> bool {
    schtasks()
        .args(["/Run", "/TN", name])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn run_as_admin(exe: &Path, parameters: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let result = unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("runas"),
            &HSTRING::from(exe.as_os_str()),
            &HSTRING::from(parameters),
            None,
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn task_xml(exe: &Path, arguments: &str, logon: bool, user: Option<&str>) -> String {
    let user = user.map_or_else(String::new, |user| format!("<UserId>{}</UserId>", escape_xml(user)));
    let triggers = if logon {
        format!("<LogonTrigger><Enabled>true</Enabled><Delay>PT10S</Delay>{user}</LogonTrigger>")
    } else {
        String::new()
    };
    let policy = if logon { "IgnoreNew" } else { "Parallel" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>LoL Recorder</Description></RegistrationInfo>
  <Triggers>{triggers}</Triggers>
  <Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>{policy}</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{}</Command><Arguments>{}</Arguments></Exec></Actions>
</Task>
"#,
        escape_xml(&exe.to_string_lossy()),
        escape_xml(arguments)
    )
}

fn create_task(name: &str, xml: &str) -> bool {
    let file = std::env::temp_dir().join(format!("lol-recorder-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    if let Err(e) = std::fs::write(&file, bytes) {
        log::error!("failed to write task file: {e}");
        return false;
    }
    let result = schtasks().args(["/Create", "/F", "/TN", name, "/XML"]).arg(&file).output();
    _ = std::fs::remove_file(&file);
    match result {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            log::error!("failed to create task {name}: {}", String::from_utf8_lossy(&output.stderr));
            false
        }
        Err(e) => {
            log::error!("failed to run schtasks: {e}");
            false
        }
    }
}

fn delete_task(name: &str) {
    _ = schtasks().args(["/Delete", "/F", "/TN", name]).output();
}

pub fn sync_tasks(run_as_admin: bool, autostart: bool) -> bool {
    if !is_elevated() {
        return false;
    }
    if !run_as_admin {
        delete_task(MANUAL_TASK);
        delete_task(LOGON_TASK);
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    create_task(MANUAL_TASK, &task_xml(&exe, RELAUNCHED_ARG, false, None));
    if autostart {
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(domain), Ok(name)) => Some(format!("{domain}\\{name}")),
            (_, Ok(name)) => Some(name),
            _ => None,
        };
        create_task(
            LOGON_TASK,
            &task_xml(&exe, &format!("{MINIMIZED_ARG} {RELAUNCHED_ARG}"), true, user.as_deref()),
        );
    } else {
        delete_task(LOGON_TASK);
    }
    true
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::task_xml;

    #[test]
    fn task_runs_with_highest_privileges_and_never_times_out() {
        let xml = task_xml(Path::new("C:\\Program Files\\LoL & Rec\\app.exe"), "--minimized", true, Some("PC\\kanmo"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<Command>C:\\Program Files\\LoL &amp; Rec\\app.exe</Command>"));
        assert!(xml.contains("<UserId>PC\\kanmo</UserId>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        let manual = task_xml(Path::new("a.exe"), "", false, None);
        assert!(!manual.contains("LogonTrigger"));
        assert!(manual.contains("<MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>"));
    }
}

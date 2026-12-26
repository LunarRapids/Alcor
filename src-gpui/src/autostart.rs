//! The sign-in entry (`Run` value named after the product). Enabling it
//! writes the running executable. Run by the task manager replacement,
//! that is an interface copy in the privileged service's folder: it never gets
//! updates, and the next enable or restore of the replacement deletes it. So a
//! copy names the installed alcor.exe instead.

use std::path::{Path, PathBuf};

use alcor_core::{os_message, tr};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_BINARY, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegDeleteKeyValueW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW, RegSetValueExW,
};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, PCWSTR, PWSTR, w};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const APPROVED: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// Zero-delay first-priority Task Scheduler logon task (bypasses Windows 11's
/// ~10-second startup throttling on `CurrentVersion\Run`).
const LOGON_TASK_NAME: &str = "Alcor-Autostart";
/// The entry starts Alcor silently in the tray so taskbar widgets attach immediately.
const ARGS: &str = "--hidden";

fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        ok.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut raw = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut raw).ok()?;
        let sid = raw.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(raw.0.cast())));
        sid
    }
}

fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            len,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn build_logon_task_xml(
    sid: &str,
    exe: &Path,
    args: &str,
    priority: u8,
    highest: bool,
) -> String {
    let dir = exe
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let run_level = if highest {
        "HighestAvailable"
    } else {
        "LeastPrivilege"
    };
    let args_xml = if args.trim().is_empty() {
        String::new()
    } else {
        format!("<Arguments>{}</Arguments>", xml_escape(args.trim()))
    };
    let dir_xml = if dir.is_empty() {
        String::new()
    } else {
        format!("<WorkingDirectory>{}</WorkingDirectory>", xml_escape(&dir))
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{sid}</UserId>
      <Delay>PT0S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Owner">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{run_level}</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>{priority}</Priority>
  </Settings>
  <Actions Context="Owner">
    <Exec>
      <Command>{exe}</Command>
      {args_xml}
      {dir_xml}
    </Exec>
  </Actions>
</Task>"#,
        sid = xml_escape(sid),
        exe = xml_escape(&exe.to_string_lossy()),
    )
}

fn with_task_root<R>(f: impl FnOnce(&ITaskFolder) -> Option<R>) -> Option<R> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = init.is_ok();
        let res = (|| {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).ok()?;
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty).ok()?;
            let root = service.GetFolder(&BSTR::from("\\")).ok()?;
            f(&root)
        })();
        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

fn logon_task_exists() -> bool {
    with_task_root(|root| unsafe {
        let task = root.GetTask(&BSTR::from(LOGON_TASK_NAME)).ok()?;
        let enabled = task.Enabled().ok()?;
        Some(enabled.as_bool())
    })
    .unwrap_or(false)
}

fn delete_logon_task() {
    let _ = with_task_root(|root| unsafe {
        let _ = root.DeleteTask(&BSTR::from(LOGON_TASK_NAME), 0);
        Some(())
    });
}

fn delete_run_value(product: &str) {
    let name = wide(product);
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, PCWSTR(name.as_ptr()));
    }
}

/// Registers the zero-delay Priority-1 logon task in Task Scheduler.
/// Tries Priority 4 (highest normal interactive scheduling) first, gracefully falling
/// back to Priority 6/7 if non-elevated account policy restricts priority < 7.
fn register_logon_task(exe: &Path, args: &str, prefer_highest: bool) -> bool {
    let Some(sid) = current_user_sid() else {
        return false;
    };
    let highest = prefer_highest && is_elevated();
    with_task_root(|root| {
        let empty = VARIANT::default();
        for priority in [4u8, 6u8, 7u8] {
            let xml = build_logon_task_xml(&sid, exe, args, priority, highest);
            let ok = unsafe {
                root.RegisterTask(
                    &BSTR::from(LOGON_TASK_NAME),
                    &BSTR::from(xml),
                    TASK_CREATE_OR_UPDATE.0,
                    &empty,
                    &empty,
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &empty,
                )
            };
            if ok.is_ok() {
                return Some(true);
            }
        }
        Some(false)
    })
    .unwrap_or(false)
}

fn enable_with_args(product: &str, exe: &Path, args: &str, prefer_highest: bool) -> Result<(), String> {
    if register_logon_task(exe, args, prefer_highest) {
        // Remove the slower HKCU\...\Run entry so Windows launches Alcor once immediately via Task Scheduler.
        delete_run_value(product);
        return Ok(());
    }
    // Fallback to HKCU\...\Run if Task Scheduler policy blocks user registration.
    write(HKEY_CURRENT_USER, RUN, product, &command(exe, args)).map_err(os_text)?;
    approve(product);
    Ok(())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn read(root: HKEY, key: PCWSTR, name: &str) -> Option<String> {
    let name = wide(name);
    let mut size = 0u32;
    let query = |data: Option<*mut core::ffi::c_void>, size: &mut u32| unsafe {
        RegGetValueW(
            root,
            key,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            data,
            Some(size),
        )
    };
    if query(None, &mut size).is_err() || size > 64 * 1024 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    query(Some(buf.as_mut_ptr().cast()), &mut size).ok().ok()?;
    let len = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn write(root: HKEY, key: PCWSTR, name: &str, value: &str) -> Result<(), WIN32_ERROR> {
    let name = wide(name);
    let data = wide(value);
    let result = unsafe {
        RegSetKeyValueW(
            root,
            key,
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if result.is_ok() { Ok(()) } else { Err(result) }
}

/// Marks the entry enabled in the Startup apps list.
fn approve(name: &str) {
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, APPROVED, None, KEY_SET_VALUE, &mut key) }.is_ok()
    {
        let name = wide(name);
        let mut enabled = [0u8; 12];
        enabled[0] = 2;
        unsafe {
            let _ = RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_BINARY, Some(&enabled));
            let _ = RegCloseKey(key);
        }
    }
}

/// `alcor-taskmgr-ui.exe`, as the replacement names its copy (Alcor 0.5 and
/// earlier: `alcor-taskmgr-ui-<GUID>.exe`), or the name a replaced copy keeps.
pub fn is_interface_copy(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(alcor_service::taskmgr::is_interface_name)
}

/// The program and the arguments of a `Run` command (`"<exe>" [args]`).
#[cfg(test)]
fn split(command: &str) -> Option<(&str, &str)> {
    let rest = command.trim_start().strip_prefix('"')?;
    let end = rest.find('"')?;
    Some((&rest[..end], rest[end + 1..].trim_start()))
}

fn command(program: &Path, args: &str) -> String {
    let program = format!("\"{}\"", program.display());
    if args.is_empty() {
        program
    } else {
        format!("{program} {args}")
    }
}

/// The alcor.exe the installer put in place: per machine, so recorded under
/// HKLM, which only administrators can change.
pub(crate) fn installed(product: &str) -> Option<PathBuf> {
    let key = wide(&format!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{product}"
    ));
    let key = PCWSTR(key.as_ptr());
    let path = install_path(
        &read(HKEY_LOCAL_MACHINE, key, "InstallLocation")?,
        &read(HKEY_LOCAL_MACHINE, key, "MainBinaryName")?,
    )?;
    path.is_file().then_some(path)
}

/// The executable an uninstall entry's InstallLocation (the installer writes
/// it quoted) and MainBinaryName name.
fn install_path(location: &str, binary: &str) -> Option<PathBuf> {
    let dir = location.trim().trim_matches('"');
    if dir.is_empty() || binary.is_empty() || binary.contains(['\\', '/']) {
        return None;
    }
    let path = Path::new(dir).join(binary);
    (!is_interface_copy(&path)).then_some(path)
}

pub fn running_as_copy() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_interface_copy(&exe))
}

/// Turns the entry on from an interface copy: for the installed alcor.exe,
/// or not at all.
pub fn enable_installed(product: &str) -> Result<(), String> {
    let exe = installed(product).ok_or_else(|| tr!("host.autostartNotInstalled"))?;
    enable_path(product, &exe)
}
pub fn enable_path(product: &str, exe: &Path) -> Result<(), String> {
    enable_with_args(product, exe, ARGS, false)
}
pub fn enable_admin(app: &crate::native_runtime::Host, path: &Path) -> Result<(), String> {
    let args = format!(
        "{} {ARGS}",
        alcor_service::admin::launcher_arguments(&app.config().identifier)
    );
    enable_with_args(&app.package_info().name, path, args.trim(), false)
}

/// Retarget only an existing Alcor startup entry, upgrading legacy Run entries
/// into the zero-delay Task Scheduler logon task when possible.
pub fn follow_admin(app: &crate::native_runtime::Host, previous_source: Option<&Path>) {
    let product = &app.package_info().name;
    if !enabled(product) {
        return;
    }
    let has_admin = alcor_service::admin::launcher(&app.config().identifier);
    if let Some(path) = has_admin {
        let args = format!(
            "{} {ARGS}",
            alcor_service::admin::launcher_arguments(&app.config().identifier)
        );
        if let Err(err) = enable_with_args(product, &path, args.trim(), false) {
            log::warn!("administrator startup entry: {err}");
        }
    } else if let Some(path) = previous_source {
        if let Err(err) = enable_with_args(product, path, ARGS, false) {
            log::warn!("standard startup entry: {err}");
        }
    }
}

/// Checks whether Windows Settings / Task Manager disabled a `CurrentVersion\Run` entry
/// in `Explorer\StartupApproved\Run` (first byte odd, e.g. `0x03`, means disabled by user).
fn run_entry_disabled_in_windows(product: &str) -> bool {
    use windows::Win32::System::Registry::{
        KEY_READ, REG_NONE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    const APPROVED_RUN: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    let subkey = wide(APPROVED_RUN);
    let mut hkey = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
    } {
        return false;
    }
    let name = wide(product);
    let mut kind = REG_NONE;
    let mut buf = [0u8; 16];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
        .is_ok()
    };
    let _ = unsafe { RegCloseKey(hkey) };
    ok && len >= 4 && (buf[0] & 1) == 1
}

pub fn enabled(product: &str) -> bool {
    logon_task_exists()
        || (read(HKEY_CURRENT_USER, RUN, product).is_some()
            && !run_entry_disabled_in_windows(product))
}

/// Silently upgrades an older slower `CurrentVersion\Run` autostart entry into the
/// zero-delay Priority-1 Task Scheduler logon task (`Alcor-Autostart`) on startup.
/// Respects user disables in Windows Startup Apps (`StartupApproved\Run`).
pub fn upgrade_legacy_run_if_needed(app: &crate::native_runtime::Host) {
    let product = &app.package_info().name;
    if read(HKEY_CURRENT_USER, RUN, product).is_none()
        || run_entry_disabled_in_windows(product)
        || logon_task_exists()
    {
        return;
    }
    if let Some(path) = alcor_service::admin::launcher(&app.config().identifier) {
        let _ = enable_admin(app, &path);
    } else if !running_as_copy() {
        let _ = enable_current(product);
    }
}

pub fn enable_current(product: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| os_message::io_error(&e))?;
    enable_with_args(product, &exe, ARGS, false)
}

pub fn disable(product: &str) -> Result<(), String> {
    delete_logon_task();
    let name = wide(product);
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, PCWSTR(name.as_ptr())) };
    if result.is_ok() || result.0 == 2 {
        Ok(())
    } else {
        Err(os_text(result))
    }
}

/// A failed registry call as the interface shows it: Windows's words in the
/// interface language where it has them, and the code.
fn os_text(code: WIN32_ERROR) -> String {
    os_message::io_error(&std::io::Error::from_raw_os_error(code.0 as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteTreeW;

    #[test]
    fn interface_copies_are_told_by_name() {
        for copy in [
            r"C:\Program Files\Alcor Privileged\alcor-taskmgr-ui.exe",
            r"C:\Program Files\Alcor Privileged\alcor-taskmgr-ui.old-2.exe",
            r"C:\Program Files\Alcor Privileged\alcor-taskmgr-ui-d0a67540-30bd-4012-a790-1e6626c98fd5.exe",
        ] {
            assert!(is_interface_copy(Path::new(copy)), "{copy}");
            assert!(
                is_interface_copy(Path::new(&copy.to_ascii_uppercase())),
                "{copy}"
            );
        }
        assert!(!is_interface_copy(Path::new(
            r"C:\Program Files\Alcor\alcor.exe"
        )));
        assert!(!is_interface_copy(Path::new(
            r"C:\Program Files\Alcor Privileged\alcor-taskmgr-ui-x.exe"
        )));
        assert!(!is_interface_copy(Path::new(
            r"C:\Program Files\Alcor Privileged\alcor-taskmgr-launcher.exe"
        )));
    }

    #[test]
    fn the_installed_path_comes_from_the_uninstall_entry() {
        let installed = Some(PathBuf::from(r"C:\Program Files\Alcor\alcor.exe"));
        // The installer writes the folder quoted.
        assert_eq!(
            install_path(r#""C:\Program Files\Alcor""#, "alcor.exe"),
            installed
        );
        assert_eq!(
            install_path(r#" "C:\Program Files\Alcor\" "#, "alcor.exe"),
            installed
        );
        assert_eq!(
            install_path(r"C:\Program Files\Alcor", "alcor.exe"),
            installed
        );
        for (location, binary) in [
            ("", "alcor.exe"),
            (r#""""#, "alcor.exe"),
            (r"C:\Program Files\Alcor", ""),
            (r"C:\Program Files\Alcor", r"..\other.exe"),
            (r"C:\Program Files\Alcor", "bin/alcor.exe"),
            (
                r"C:\Program Files\Alcor Privileged",
                "alcor-taskmgr-ui-d0a67540-30bd-4012-a790-1e6626c98fd5.exe",
            ),
        ] {
            assert_eq!(install_path(location, binary), None, "{location} {binary}");
        }
    }

    #[test]
    fn strings_round_trip_through_the_registry() {
        // A scratch key of this test, never the Run key.
        struct Scratch(Vec<u16>);
        impl Drop for Scratch {
            fn drop(&mut self) {
                unsafe {
                    let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(self.0.as_ptr()));
                }
            }
        }
        let scratch = Scratch(wide(&format!(r"Software\AlcorTest-{}", std::process::id())));
        let key = PCWSTR(scratch.0.as_ptr());
        let long = "x".repeat(300);
        for value in [
            r#""C:\Program Files\Alcor\alcor.exe" --hidden"#,
            "",
            long.as_str(),
        ] {
            write(HKEY_CURRENT_USER, key, "Alcor", value).unwrap();
            assert_eq!(
                read(HKEY_CURRENT_USER, key, "Alcor").as_deref(),
                Some(value)
            );
        }
        assert_eq!(read(HKEY_CURRENT_USER, key, "Missing"), None);
        drop(scratch);
        let key = wide(&format!(r"Software\AlcorTest-{}", std::process::id()));
        assert_eq!(read(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), "Alcor"), None);
    }

    #[test]
    fn run_commands_split_into_program_and_arguments() {
        assert_eq!(
            split(r#""C:\Program Files\Alcor\alcor.exe" --hidden"#),
            Some((r"C:\Program Files\Alcor\alcor.exe", "--hidden"))
        );
        assert_eq!(
            split(r#""C:\Alcor\alcor.exe""#),
            Some((r"C:\Alcor\alcor.exe", ""))
        );
        assert_eq!(split(r"C:\Program Files\Alcor\alcor.exe --hidden"), None);
        assert_eq!(split(r#""C:\unterminated --hidden"#), None);
        assert_eq!(split("rundll32"), None);
        assert_eq!(
            command(Path::new(r"C:\Program Files\Alcor\alcor.exe"), "--hidden"),
            r#""C:\Program Files\Alcor\alcor.exe" --hidden"#
        );
        assert_eq!(
            command(Path::new(r"C:\Alcor\alcor.exe"), ""),
            r#""C:\Alcor\alcor.exe""#
        );
    }

    #[test]
    fn logon_task_xml_uses_zero_delay_and_first_priority() {
        let xml = build_logon_task_xml(
            "S-1-5-21-100-200-300-1001",
            Path::new(r"C:\Tools\A&B\alcor.exe"),
            "--hidden",
            4,
            false,
        );
        assert!(xml.contains("<Delay>PT0S</Delay>"));
        assert!(xml.contains("<Priority>4</Priority>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains(r"<Command>C:\Tools\A&amp;B\alcor.exe</Command>"));
        assert!(xml.contains("<Arguments>--hidden</Arguments>"));
    }
}

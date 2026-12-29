//! Per-application Windows Firewall network blocking (`INetFwPolicy2`), managing
//! paired Outbound + Inbound block rules under a unified `Alcor Block:` naming prefix.
//!
//! Safety & privilege rules:
//! - Creating or removing firewall rules requires administrator privileges (returns
//!   `FirewallError::RequiresAdmin` cleanly when unelevated).
//! - Core Windows system processes and Alcor's own executable are hardcoded as protected
//!   and can NEVER be blocked.
//! - Listing existing `Alcor Block:` rules works with standard user privileges.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

/// Prefix shared by every Windows Firewall rule managed by Alcor.
pub const RULE_PREFIX: &str = "Alcor Block: ";
const RULE_DESCRIPTION: &str = "Managed by Alcor";

/// An application currently blocked from network access by Alcor's firewall rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedApp {
    /// Executable filename (e.g. `app.exe`).
    pub name: String,
    /// Full normalized executable path on disk.
    pub path: String,
    pub outbound_blocked: bool,
    pub inbound_blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirewallError {
    RequiresAdmin,
    ProtectedProcess,
    InvalidPath,
    FirewallDisabled,
    ComFailure(String),
}

impl std::fmt::Display for FirewallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequiresAdmin => write!(f, "administrator privileges required"),
            Self::ProtectedProcess => write!(f, "protected system or Alcor process"),
            Self::InvalidPath => write!(f, "invalid executable path"),
            Self::FirewallDisabled => write!(f, "windows firewall is disabled"),
            Self::ComFailure(msg) => write!(f, "windows firewall error: {msg}"),
        }
    }
}

impl std::error::Error for FirewallError {}

/// Normalizes a Windows executable path for consistent comparison and firewall rule matching.
pub fn normalize_exe_path(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"').trim();
    if trimmed.len() >= 8 {
        let head = &trimmed.as_bytes()[..8];
        if head.eq_ignore_ascii_case(br"\\?\UNC\") || head.eq_ignore_ascii_case(br"\??\UNC\") {
            return format!(r"\\{}", trimmed[8..].replace('/', "\\"));
        }
    }
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .or_else(|| trimmed.strip_prefix(r"\\.\"))
        .unwrap_or(trimmed);
    stripped.replace('/', "\\")
}

/// Writes the canonical lowercase executable key into a caller-provided buffer
/// without allocating (once the buffer has capacity).
pub fn exe_path_key_into(path: &str, out: &mut String) {
    out.clear();
    let trimmed = path.trim().trim_matches('"').trim();
    let rest = if trimmed.len() >= 8 {
        let head = &trimmed.as_bytes()[..8];
        if head.eq_ignore_ascii_case(br"\\?\UNC\") || head.eq_ignore_ascii_case(br"\??\UNC\") {
            out.push_str(r"\\");
            &trimmed[8..]
        } else {
            trimmed
                .strip_prefix(r"\\?\")
                .or_else(|| trimmed.strip_prefix(r"\??\"))
                .or_else(|| trimmed.strip_prefix(r"\\.\"))
                .unwrap_or(trimmed)
        }
    } else {
        trimmed
            .strip_prefix(r"\\?\")
            .or_else(|| trimmed.strip_prefix(r"\??\"))
            .or_else(|| trimmed.strip_prefix(r"\\.\"))
            .unwrap_or(trimmed)
    };
    out.reserve(rest.len());
    for ch in rest.chars() {
        out.push(if ch == '/' {
            '\\'
        } else {
            ch.to_ascii_lowercase()
        });
    }
}

/// Lowercase canonical key used for HashSet/Map comparisons across processes and rules.
pub fn exe_path_key(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    exe_path_key_into(path, &mut out);
    out
}

/// Extracts the executable filename from a path.
pub fn exe_file_name(path: &str) -> String {
    let norm = normalize_exe_path(path);
    norm.rsplit('\\').next().unwrap_or(&norm).to_owned()
}

/// Hardcoded protection for Alcor itself and Windows core OS processes so users cannot
/// accidentally lock themselves out of Windows networking or Alcor updates.
pub fn is_protected_process(exe_path: &str) -> bool {
    let norm = normalize_exe_path(exe_path);
    if norm.is_empty() {
        return true;
    }
    if let Ok(self_exe) = std::env::current_exe() {
        let self_norm = normalize_exe_path(&self_exe.to_string_lossy());
        if !self_norm.is_empty() && norm.eq_ignore_ascii_case(&self_norm) {
            return true;
        }
    }
    let file_lower = exe_file_name(&norm).to_ascii_lowercase();
    const PROTECTED_EXES: &[&str] = &[
        "system",
        "registry",
        "memory compression",
        "ntoskrnl.exe",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "services.exe",
        "lsass.exe",
        "lsaIso.exe",
        "winlogon.exe",
        "svchost.exe",
        "dwm.exe",
        "explorer.exe",
        "sihost.exe",
        "fontdrvhost.exe",
        "spoolsv.exe",
        "msmpeng.exe",
        "securityhealthservice.exe",
        "securityhealthsystray.exe",
        "dashost.exe",
        "dllhost.exe",
        "taskhostw.exe",
        "runtimebroker.exe",
        "shellexperiencehost.exe",
        "startmenuexperiencehost.exe",
        "searchhost.exe",
        "alcor.exe",
        "alcor-service.exe",
    ];
    PROTECTED_EXES
        .iter()
        .any(|&p| p.eq_ignore_ascii_case(&file_lower))
}

fn rule_names_for(exe_path: &str) -> (String, String) {
    let file = exe_file_name(exe_path);
    // Include a short deterministic hash of the full path so two different folders with
    // the same exe filename never collide in Windows Firewall rules.
    let mut hash: u32 = 2166136261;
    for b in exe_path_key(exe_path).as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(16777619);
    }
    let tag = format!("{:06x}", hash & 0x00FF_FFFF);
    (
        format!("{RULE_PREFIX}{file} [{tag}] (Out)"),
        format!("{RULE_PREFIX}{file} [{tag}] (In)"),
    )
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows::Win32::Foundation::{S_FALSE, VARIANT_TRUE};
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, NET_FW_ACTION_BLOCK, NET_FW_PROFILE2_ALL,
        NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC,
        NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT, NetFwPolicy2, NetFwRule,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::Ole::IEnumVARIANT;
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::{BSTR, Interface};

    struct ComGuard(bool);
    impl ComGuard {
        fn enter() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn policy() -> Result<INetFwPolicy2, FirewallError> {
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))
    }

    /// Returns true if COM error indicates the Windows Firewall service (`MpsSvc`)
    /// is stopped or unavailable.
    fn is_service_stopped_hresult(code: u32) -> bool {
        matches!(
            code,
            0x8007_06D9 // EPT_S_NOT_REGISTERED (Windows Firewall service stopped)
                | 0x8007_06BA // RPC_S_SERVER_UNAVAILABLE
                | 0x8007_0422 // ERROR_SERVICE_DISABLED
                | 0x8007_0426 // ERROR_SERVICE_NOT_ACTIVE
        )
    }

    /// Checks whether Windows Firewall is currently enabled for at least one active
    /// network profile (Domain / Private / Public).
    fn is_firewall_enabled_in_policy(pol: &INetFwPolicy2) -> Result<bool, FirewallError> {
        let profiles = [
            NET_FW_PROFILE2_DOMAIN,
            NET_FW_PROFILE2_PRIVATE,
            NET_FW_PROFILE2_PUBLIC,
        ];
        let current_mask = match unsafe { pol.CurrentProfileTypes() } {
            Ok(mask) => mask,
            Err(e) => {
                let code = e.code().0 as u32;
                if is_service_stopped_hresult(code) {
                    return Ok(false);
                }
                return Err(FirewallError::ComFailure(format!("{code:#x}")));
            }
        };
        let active_profiles: Vec<_> = profiles
            .into_iter()
            .filter(|p| (current_mask & p.0) != 0)
            .collect();
        let to_check = if active_profiles.is_empty() {
            profiles.as_slice()
        } else {
            active_profiles.as_slice()
        };
        for &prof in to_check {
            match unsafe { pol.get_FirewallEnabled(prof) } {
                Ok(enabled) if enabled == VARIANT_TRUE => return Ok(true),
                Ok(_) => {}
                Err(e) => {
                    let code = e.code().0 as u32;
                    if is_service_stopped_hresult(code) {
                        return Ok(false);
                    }
                    return Err(FirewallError::ComFailure(format!("{code:#x}")));
                }
            }
        }
        Ok(false)
    }

    /// Returns whether Windows Defender Firewall is currently enabled on the active profile.
    pub fn is_firewall_enabled() -> bool {
        let _com = ComGuard::enter();
        let Ok(pol) = policy() else {
            return false;
        };
        is_firewall_enabled_in_policy(&pol).unwrap_or(false)
    }

    fn iter_alcor_rules(
        policy: &INetFwPolicy2,
        include_disabled: bool,
    ) -> Result<Vec<(String, String, bool, bool)>, FirewallError> {
        let rules = unsafe { policy.Rules() }
            .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))?;
        let unk = unsafe { rules._NewEnum() }
            .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))?;
        let enum_var: IEnumVARIANT = unk
            .cast()
            .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))?;

        let mut found = Vec::new();
        let mut batch: [VARIANT; 32] = std::array::from_fn(|_| VARIANT::default());
        loop {
            let mut fetched = 0u32;
            let hr = unsafe { enum_var.Next(&mut batch, &mut fetched) };
            if hr.is_err() {
                return Err(FirewallError::ComFailure(format!("{:#x}", hr.0)));
            }
            if fetched == 0 {
                break;
            }
            let count = (fetched as usize).min(batch.len());
            for item in &mut batch[..count] {
                let unk = windows::core::IUnknown::try_from(&*item).ok().or_else(|| {
                    windows::Win32::System::Com::IDispatch::try_from(&*item)
                        .ok()
                        .and_then(|d| d.cast::<windows::core::IUnknown>().ok())
                });
                if let Some(rule) = unk.and_then(|u| u.cast::<INetFwRule>().ok()) {
                    let name = unsafe { rule.Name() }
                        .map(|b| String::from_utf16_lossy(&b))
                        .unwrap_or_default();
                    if name.starts_with(RULE_PREFIX) {
                        let app = unsafe { rule.ApplicationName() }
                            .map(|b| String::from_utf16_lossy(&b))
                            .unwrap_or_default();
                        let dir = unsafe { rule.Direction() }.ok();
                        let enabled = unsafe { rule.Enabled() }.ok() == Some(VARIANT_TRUE);
                        if (enabled || include_disabled) && !app.is_empty() {
                            let is_out = dir == Some(NET_FW_RULE_DIR_OUT);
                            let is_in = dir == Some(NET_FW_RULE_DIR_IN);
                            found.push((name, normalize_exe_path(&app), is_out, is_in));
                        }
                    }
                }
                *item = VARIANT::default();
            }
            if hr == S_FALSE {
                break;
            }
        }
        Ok(found)
    }

    pub fn list_blocked_apps() -> Result<Vec<BlockedApp>, FirewallError> {
        let _com = ComGuard::enter();
        let pol = policy()?;
        let entries = iter_alcor_rules(&pol, false)?;
        let mut by_key: BTreeMap<String, BlockedApp> = BTreeMap::new();
        for (_name, path, is_out, is_in) in entries {
            let key = exe_path_key(&path);
            let entry = by_key.entry(key).or_insert_with(|| BlockedApp {
                name: exe_file_name(&path),
                path: path.clone(),
                outbound_blocked: false,
                inbound_blocked: false,
            });
            entry.outbound_blocked |= is_out;
            entry.inbound_blocked |= is_in;
        }
        Ok(by_key.into_values().collect())
    }

    fn add_rule(
        rules: &windows::Win32::NetworkManagement::WindowsFirewall::INetFwRules,
        rule_name: &str,
        exe_path: &str,
        outbound: bool,
    ) -> Result<(), FirewallError> {
        let rule: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))?;
        unsafe {
            rule.SetName(&BSTR::from(rule_name))
                .and_then(|_| rule.SetDescription(&BSTR::from(RULE_DESCRIPTION)))
                .and_then(|_| rule.SetApplicationName(&BSTR::from(exe_path)))
                .and_then(|_| {
                    rule.SetDirection(if outbound {
                        NET_FW_RULE_DIR_OUT
                    } else {
                        NET_FW_RULE_DIR_IN
                    })
                })
                .and_then(|_| rule.SetAction(NET_FW_ACTION_BLOCK))
                .and_then(|_| rule.SetProfiles(NET_FW_PROFILE2_ALL.0))
                .and_then(|_| rule.SetEnabled(VARIANT_TRUE))
                .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))?;
            // Remove any pre-existing rule with the exact same name before adding.
            let _ = rules.Remove(&BSTR::from(rule_name));
            rules.Add(&rule).map_err(|e| {
                let code = e.code().0 as u32;
                if code == 0x8007_0005 {
                    FirewallError::RequiresAdmin
                } else {
                    FirewallError::ComFailure(format!("{code:#x}"))
                }
            })
        }
    }

    pub fn block_app(exe_path: &str) -> Result<(), FirewallError> {
        if !crate::privilege::is_elevated() {
            return Err(FirewallError::RequiresAdmin);
        }
        let norm = normalize_exe_path(exe_path);
        if norm.is_empty() || !norm.to_ascii_lowercase().ends_with(".exe") {
            return Err(FirewallError::InvalidPath);
        }
        if is_protected_process(&norm) {
            return Err(FirewallError::ProtectedProcess);
        }
        let _com = ComGuard::enter();
        let pol = policy()?;
        if !is_firewall_enabled_in_policy(&pol)? {
            return Err(FirewallError::FirewallDisabled);
        }
        let rules = unsafe { pol.Rules() }
            .map_err(|e| {
                let code = e.code().0 as u32;
                if is_service_stopped_hresult(code) {
                    FirewallError::FirewallDisabled
                } else {
                    FirewallError::ComFailure(format!("{code:#x}"))
                }
            })?;
        let (out_name, in_name) = rule_names_for(&norm);
        add_rule(&rules, &out_name, &norm, true)?;
        if let Err(err) = add_rule(&rules, &in_name, &norm, false) {
            let _ = unsafe { rules.Remove(&BSTR::from(out_name.as_str())) };
            return Err(err);
        }
        Ok(())
    }

    fn remove_rule(
        rules: &windows::Win32::NetworkManagement::WindowsFirewall::INetFwRules,
        rule_name: &str,
        ignore_missing: bool,
    ) -> Result<(), FirewallError> {
        match unsafe { rules.Remove(&BSTR::from(rule_name)) } {
            Ok(()) => Ok(()),
            Err(e) => {
                let code = e.code().0 as u32;
                if ignore_missing && code == 0x8007_0002 {
                    Ok(())
                } else if code == 0x8007_0005 {
                    Err(FirewallError::RequiresAdmin)
                } else {
                    Err(FirewallError::ComFailure(format!("{code:#x}")))
                }
            }
        }
    }

    pub fn unblock_app(exe_path: &str) -> Result<(), FirewallError> {
        if !crate::privilege::is_elevated() {
            return Err(FirewallError::RequiresAdmin);
        }
        let target_key = exe_path_key(exe_path);
        if target_key.is_empty() {
            return Err(FirewallError::InvalidPath);
        }
        let _com = ComGuard::enter();
        let pol = policy()?;
        // Enumerate disabled Alcor rules as well so user-disabled rules are never orphaned.
        let entries = iter_alcor_rules(&pol, true)?;
        let rules = unsafe { pol.Rules() }
            .map_err(|e| FirewallError::ComFailure(format!("{:#x}", e.code().0)))?;
        let mut removed = false;
        for (rule_name, app_path, _, _) in entries {
            if exe_path_key(&app_path) == target_key {
                remove_rule(&rules, &rule_name, true)?;
                removed = true;
            }
        }
        // Fallback: also try deterministic names directly.
        if !removed {
            let norm = normalize_exe_path(exe_path);
            let (out_name, in_name) = rule_names_for(&norm);
            remove_rule(&rules, &out_name, true)?;
            remove_rule(&rules, &in_name, true)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use native::{block_app, is_firewall_enabled, list_blocked_apps, unblock_app};

#[cfg(not(windows))]
pub fn is_firewall_enabled() -> bool {
    true
}

#[cfg(not(windows))]
pub fn list_blocked_apps() -> Result<Vec<BlockedApp>, FirewallError> {
    Ok(Vec::new())
}

#[cfg(not(windows))]
pub fn block_app(_exe_path: &str) -> Result<(), FirewallError> {
    Err(FirewallError::RequiresAdmin)
}

#[cfg(not(windows))]
pub fn unblock_app(_exe_path: &str) -> Result<(), FirewallError> {
    Err(FirewallError::RequiresAdmin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_windows_core_and_alcor() {
        assert!(is_protected_process(r"C:\Windows\System32\svchost.exe"));
        assert!(is_protected_process(r"C:\Windows\explorer.exe"));
        assert!(is_protected_process(r"D:\Tools\Alcor\alcor.exe"));
        assert!(is_protected_process(""));
        assert!(!is_protected_process(r"C:\Program Files\Contoso\app.exe"));
    }

    #[test]
    fn normalizes_paths_and_generates_distinct_rule_names() {
        assert_eq!(
            normalize_exe_path(r#"\\?\C:/Program Files/Contoso/app.exe"#),
            r"C:\Program Files\Contoso\app.exe"
        );
        let (out1, in1) = rule_names_for(r"C:\DirA\app.exe");
        let (out2, in2) = rule_names_for(r"C:\DirB\app.exe");
        assert!(out1.starts_with(RULE_PREFIX));
        assert!(in1.ends_with("(In)"));
        assert!(out1.ends_with("(Out)"));
        assert_ne!(out1, out2);
        assert_ne!(in1, in2);
    }

    #[test]
    fn exe_path_key_into_matches_exe_path_key_and_reuses_buffer() {
        let samples = [
            r#" "C:/Program Files/Contoso/App.EXE" "#,
            r"\\?\C:\Tools\Demo\Run.Exe",
            r"\??\D:\Games/Title/Game.exe",
            r"\\.\E:\Bin\Tool.EXE",
            r"\\?\UNC\Server\Share/Sub/App.EXE",
            r"\??\UNC\Files\Apps\Client.exe",
            "",
        ];
        let mut buf = String::with_capacity(128);
        for s in samples {
            exe_path_key_into(s, &mut buf);
            assert_eq!(buf, exe_path_key(s));
            assert_eq!(buf, normalize_exe_path(s).to_ascii_lowercase());
        }
    }
}

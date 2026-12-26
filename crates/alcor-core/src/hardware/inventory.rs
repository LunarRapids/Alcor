//! On-demand static hardware & OS inventory (pure Win32 / SMBIOS / SetupAPI / Registry,
//! zero WMI, zero background polling). Reads raw unmodified manufacturer & device strings.

use std::collections::HashSet;

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct HardwareInventory {
    pub board_product: String,
    pub board_manufacturer: String,
    pub os_name: String,
    pub os_detail: String,
    #[serde(default)]
    pub bios_version: String,
    #[serde(default)]
    pub bios_date: String,
    #[serde(default)]
    pub power_plan: String,
    #[serde(default)]
    pub hags_enabled: Option<bool>,
    #[serde(default)]
    pub gpu_drivers: Vec<String>,
    pub memory_modules: Vec<String>,
    pub monitors: Vec<String>,
    pub audio_devices: Vec<String>,
}

#[cfg(windows)]
pub fn collect_hardware_inventory() -> HardwareInventory {
    let (board_manufacturer, board_product) = read_baseboard();
    let (os_name, os_detail) = read_os_info();
    let (bios_version, bios_date) = read_bios_info();
    let power_plan = read_active_power_plan_name();
    let hags_enabled = read_hags_enabled();
    let gpu_drivers = read_gpu_driver_versions();
    let memory_modules = read_smbios_memory_modules();
    let monitors = read_monitors_ccd();
    let audio_devices = read_hardware_audio_devices();

    HardwareInventory {
        board_product,
        board_manufacturer,
        os_name,
        os_detail,
        bios_version,
        bios_date,
        power_plan,
        hags_enabled,
        gpu_drivers,
        memory_modules,
        monitors,
        audio_devices,
    }
}

#[cfg(not(windows))]
pub fn collect_hardware_inventory() -> HardwareInventory {
    HardwareInventory::default()
}

#[cfg(windows)]
fn reg_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value: &str,
) -> Option<String> {
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;

    let sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let val_w: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut size = 0u32;
    let st = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if st.is_err() || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let st = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if st.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(windows)]
fn reg_u32(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value: &str,
) -> Option<u32> {
    use windows::Win32::System::Registry::{RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::PCWSTR;

    let sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let val_w: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut out = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let st = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(val_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut out).cast()),
            Some(&mut size),
        )
    };
    st.is_ok().then_some(out)
}

#[cfg(windows)]
fn read_baseboard() -> (String, String) {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    const KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
    let mfr = reg_string(HKEY_LOCAL_MACHINE, KEY, "BaseBoardManufacturer")
        .or_else(|| reg_string(HKEY_LOCAL_MACHINE, KEY, "SystemManufacturer"))
        .unwrap_or_default();
    let prod = reg_string(HKEY_LOCAL_MACHINE, KEY, "BaseBoardProduct")
        .or_else(|| reg_string(HKEY_LOCAL_MACHINE, KEY, "SystemProductName"))
        .unwrap_or_default();
    (mfr, prod)
}

#[cfg(windows)]
fn read_os_info() -> (String, String) {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build_str = reg_string(HKEY_LOCAL_MACHINE, KEY, "CurrentBuildNumber")
        .or_else(|| reg_string(HKEY_LOCAL_MACHINE, KEY, "CurrentBuild"))
        .unwrap_or_default();
    let build_num: u32 = build_str.parse().unwrap_or(0);
    let ubr = reg_u32(HKEY_LOCAL_MACHINE, KEY, "UBR");
    let display_ver = reg_string(HKEY_LOCAL_MACHINE, KEY, "DisplayVersion")
        .or_else(|| reg_string(HKEY_LOCAL_MACHINE, KEY, "ReleaseId"))
        .unwrap_or_default();

    let mut product = reg_string(HKEY_LOCAL_MACHINE, KEY, "ProductName")
        .unwrap_or_else(|| "Windows".to_string());
    // Windows 11 keeps "Windows 10" in Registry ProductName for app-compat even on builds >= 22000.
    if build_num >= 22000 && product.contains("Windows 10") {
        product = product.replace("Windows 10", "Windows 11");
    }
    if !product.starts_with("Microsoft ") {
        product = format!("Microsoft {product}");
    }

    let arch = if cfg!(target_arch = "x86_64") || cfg!(target_arch = "aarch64") {
        "64-bit"
    } else {
        "32-bit"
    };

    let mut parts = Vec::new();
    if !display_ver.is_empty() {
        parts.push(display_ver);
    }
    if !build_str.is_empty() {
        match ubr {
            Some(u) => parts.push(format!("Build {build_str}.{u}")),
            None => parts.push(format!("Build {build_str}")),
        }
    }
    parts.push(arch.to_string());
    (product, parts.join(" / "))
}

/// Fast cached compact OS version string for UI headers (e.g. `"Windows 11 24H2 (26100)"`),
/// reading only CurrentVersion registry values once per process without hardware enumeration.
pub fn quick_os_version_label() -> String {
    static CACHED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            #[cfg(windows)]
            {
                use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
                const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
                let build_str = reg_string(HKEY_LOCAL_MACHINE, KEY, "CurrentBuildNumber")
                    .or_else(|| reg_string(HKEY_LOCAL_MACHINE, KEY, "CurrentBuild"))
                    .unwrap_or_default();
                let build_num: u32 = build_str.parse().unwrap_or(0);
                let display_ver = reg_string(HKEY_LOCAL_MACHINE, KEY, "DisplayVersion")
                    .or_else(|| reg_string(HKEY_LOCAL_MACHINE, KEY, "ReleaseId"))
                    .unwrap_or_default();
                let mut product = reg_string(HKEY_LOCAL_MACHINE, KEY, "ProductName")
                    .unwrap_or_else(|| "Windows".to_string());
                if build_num >= 22000 && product.contains("Windows 10") {
                    product = product.replace("Windows 10", "Windows 11");
                }
                let product = product
                    .strip_prefix("Microsoft ")
                    .unwrap_or(&product)
                    .trim()
                    .to_string();
                let mut out = product;
                if !display_ver.is_empty() {
                    out.push(' ');
                    out.push_str(&display_ver);
                }
                if !build_str.is_empty() {
                    out.push_str(&format!(" ({build_str})"));
                }
                out
            }
            #[cfg(not(windows))]
            {
                "Windows".to_string()
            }
        })
        .clone()
}

#[cfg(windows)]
fn read_smbios_memory_modules() -> Vec<String> {
    use windows::Win32::System::SystemInformation::{
        FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
    };

    const RSMB: FIRMWARE_TABLE_PROVIDER = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    if size == 0 {
        return Vec::new();
    }
    let mut raw = vec![0u8; size as usize];
    if unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut raw)) } == 0 || raw.len() < 8 {
        return Vec::new();
    }
    let table_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let table = &raw[8..(8 + table_len).min(raw.len())];

    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let kind = table[pos];
        let len = table[pos + 1] as usize;
        if len < 4 || pos + len > table.len() {
            break;
        }
        let formatted = &table[pos..pos + len];
        let mut end = pos + len;
        while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
            end += 1;
        }
        let strings_slice = &table[(pos + len)..end.min(table.len())];
        if kind == 17 && len >= 0x17 {
            if let Some(line) = parse_smbios_mem_module(formatted, strings_slice) {
                out.push(line);
            }
        }
        if kind == 127 {
            break;
        }
        pos = end + 2;
    }
    out
}

#[cfg(windows)]
fn smbios_string(strings_slice: &[u8], idx: u8) -> Option<String> {
    if idx == 0 {
        return None;
    }
    let mut current = 1u8;
    for part in strings_slice.split(|&b| b == 0) {
        if current == idx {
            let s = String::from_utf8_lossy(part).trim().to_string();
            let lower = s.to_ascii_lowercase();
            if s.is_empty()
                || lower == "unknown"
                || lower == "none"
                || lower == "no dimm"
                || lower == "to be filled by o.e.m."
                || lower.starts_with("manufacturer")
            {
                return None;
            }
            return Some(s);
        }
        current = current.saturating_add(1);
    }
    None
}

#[cfg(windows)]
fn parse_smbios_mem_module(d: &[u8], strings: &[u8]) -> Option<String> {
    let u16_at = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| {
        d.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let raw_size = u16_at(0x0C).unwrap_or(0);
    if raw_size == 0 || raw_size == 0xFFFF {
        return None;
    }
    let mb: u64 = if raw_size == 0x7FFF {
        u64::from(u32_at(0x1C).unwrap_or(0) & 0x7FFF_FFFF)
    } else if (raw_size & 0x8000) != 0 {
        u64::from(raw_size & 0x7FFF) / 1024
    } else {
        u64::from(raw_size)
    };
    let cap_str = if mb >= 1024 && mb % 1024 == 0 {
        format!("{} GB", mb / 1024)
    } else if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0)
    } else {
        format!("{mb} MB")
    };

    let mem_type = match d.get(0x12).copied().unwrap_or(0) {
        0x14 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        _ => "",
    };

    let configured_speed = if d.len() >= 0x22 { u16_at(0x20) } else { None };
    let speed = configured_speed
        .filter(|&s| s != 0 && s != 0xFFFF)
        .or_else(|| u16_at(0x15).filter(|&s| s != 0 && s != 0xFFFF));

    let mfr = d
        .get(0x17)
        .copied()
        .and_then(|idx| smbios_string(strings, idx));
    let part = d
        .get(0x1A)
        .copied()
        .and_then(|idx| smbios_string(strings, idx));

    let mut head = cap_str;
    if !mem_type.is_empty() {
        head.push(' ');
        head.push_str(mem_type);
    }
    if let Some(spd) = speed {
        head.push_str(&format!(" {spd} MHz"));
    }
    match (mfr, part) {
        (Some(m), Some(p)) => Some(format!("{head} ({m} {p})")),
        (Some(m), None) => Some(format!("{head} ({m})")),
        (None, Some(p)) => Some(format!("{head} ({p})")),
        (None, None) => Some(head),
    }
}

#[cfg(windows)]
fn read_bios_info() -> (String, String) {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    const KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
    let ver = reg_string(HKEY_LOCAL_MACHINE, KEY, "BIOSVersion").unwrap_or_default();
    let date = reg_string(HKEY_LOCAL_MACHINE, KEY, "BIOSReleaseDate").unwrap_or_default();
    (ver, date)
}

#[cfg(windows)]
fn read_hags_enabled() -> Option<bool> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let val = reg_u32(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
        "HwSchMode",
    )?;
    Some(val == 2)
}

#[cfg(windows)]
fn read_active_power_plan_name() -> String {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadFriendlyName};
    use windows::core::GUID;
    unsafe {
        let mut scheme_ptr: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut scheme_ptr).is_err() || scheme_ptr.is_null() {
            return String::new();
        }
        let scheme = *scheme_ptr;
        let _ = LocalFree(Some(HLOCAL(scheme_ptr.cast())));
        let mut size = 0u32;
        let _ = PowerReadFriendlyName(None, Some(&scheme), None, None, None, &mut size);
        if size < 2 || size > 1024 {
            return format!("{scheme:?}");
        }
        let mut buf = vec![0u8; size as usize];
        if PowerReadFriendlyName(
            None,
            Some(&scheme),
            None,
            None,
            Some(buf.as_mut_ptr()),
            &mut size,
        )
        .is_err()
        {
            return format!("{scheme:?}");
        }
        let words: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&w| w != 0)
            .collect();
        String::from_utf16_lossy(&words).trim().to_string()
    }
}

#[cfg(windows)]
fn read_gpu_driver_versions() -> Vec<String> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for i in 0..16u32 {
        let sub = format!(
            r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e968-e325-11ce-bfc1-08002be10318}}\{i:04}"
        );
        let Some(desc) = reg_string(HKEY_LOCAL_MACHINE, &sub, "DriverDesc") else {
            continue;
        };
        let ver = reg_string(HKEY_LOCAL_MACHINE, &sub, "DriverVersion").unwrap_or_default();
        let date = reg_string(HKEY_LOCAL_MACHINE, &sub, "DriverDate").unwrap_or_default();
        let entry = match (ver.is_empty(), date.is_empty()) {
            (false, false) => format!("{desc} ({ver}, {date})"),
            (false, true) => format!("{desc} ({ver})"),
            (true, _) => desc,
        };
        if seen.insert(entry.clone()) {
            out.push(entry);
        }
    }
    out
}

#[cfg(windows)]
struct EdidMeta {
    friendly: String,
    pnp_id: String,
    diag_inches: Option<f64>,
}

#[cfg(windows)]
fn parse_edid_meta(edid: &[u8]) -> Option<EdidMeta> {
    if edid.len() < 128 || edid[0..8] != [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00] {
        return None;
    }
    let mfr_bits = u16::from_be_bytes([edid[8], edid[9]]);
    let c1 = (((mfr_bits >> 10) & 0x1F) as u8).saturating_add(b'@') as char;
    let c2 = (((mfr_bits >> 5) & 0x1F) as u8).saturating_add(b'@') as char;
    let c3 = ((mfr_bits & 0x1F) as u8).saturating_add(b'@') as char;
    let prod_code = u16::from_le_bytes([edid[10], edid[11]]);
    let pnp_id = format!("{c1}{c2}{c3}{prod_code:04X}");

    let mut friendly = String::new();
    for offset in [54usize, 72, 90, 108] {
        if edid[offset] == 0 && edid[offset + 1] == 0 && edid[offset + 3] == 0xFC {
            let text_bytes = &edid[(offset + 5)..(offset + 18)];
            let raw: String = text_bytes
                .iter()
                .take_while(|&&b| b != 0x0A && b != 0x00)
                .map(|&b| b as char)
                .collect();
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                friendly = trimmed.to_string();
                break;
            }
        }
    }

    let diag_inches = {
        let mut mm_w = 0u32;
        let mut mm_h = 0u32;
        if edid[54] != 0 || edid[55] != 0 {
            mm_w = u32::from(edid[66]) | (u32::from((edid[68] >> 4) & 0x0F) << 8);
            mm_h = u32::from(edid[67]) | (u32::from(edid[68] & 0x0F) << 8);
        }
        if mm_w >= 100 && mm_h >= 60 {
            Some(((mm_w as f64).hypot(mm_h as f64)) / 25.4)
        } else if edid[21] > 0 && edid[22] > 0 {
            Some(((edid[21] as f64).hypot(edid[22] as f64)) / 2.54)
        } else {
            None
        }
    };

    Some(EdidMeta {
        friendly,
        pnp_id,
        diag_inches: diag_inches.filter(|&d| (5.0..=120.0).contains(&d)),
    })
}

#[cfg(windows)]
fn read_edid_map() -> std::collections::HashMap<String, EdidMeta> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DICS_FLAG_GLOBAL, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, DIREG_DEV, SP_DEVINFO_DATA,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceInstanceIdW, SetupDiOpenDevRegKey,
    };
    use windows::Win32::System::Registry::{KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegQueryValueExW};
    use windows::core::{GUID, PCWSTR, w};

    const GUID_DEVINTERFACE_MONITOR: GUID =
        GUID::from_u128(0xe6f07b5f_ee97_4a90_b076_33f57bf4eaa7);

    let mut map = std::collections::HashMap::new();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_MONITOR),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        ) else {
            return map;
        };

        let mut idx = 0u32;
        loop {
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(set, idx, &mut dev).is_err() {
                break;
            }
            idx += 1;
            let mut id_buf = [0u16; 260];
            let inst_key = if SetupDiGetDeviceInstanceIdW(set, &dev, Some(&mut id_buf), None).is_ok()
            {
                let len = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
                String::from_utf16_lossy(&id_buf[..len])
                    .to_ascii_uppercase()
                    .replace('\\', "#")
            } else {
                String::new()
            };
            let Ok(hkey) = SetupDiOpenDevRegKey(
                set,
                &dev,
                DICS_FLAG_GLOBAL.0,
                0,
                DIREG_DEV,
                KEY_READ.0,
            ) else {
                continue;
            };
            let mut edid = [0u8; 256];
            let mut len = edid.len() as u32;
            let mut kind = REG_VALUE_TYPE::default();
            let ok = RegQueryValueExW(
                hkey,
                w!("EDID"),
                None,
                Some(&mut kind),
                Some(edid.as_mut_ptr()),
                Some(&mut len),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            if ok && len >= 128 {
                if let Some(meta) = parse_edid_meta(&edid[..len as usize]) {
                    if !inst_key.is_empty() {
                        map.insert(inst_key, meta);
                    }
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    map
}

#[cfg(windows)]
fn read_monitors_ccd() -> Vec<String> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsExW, MONITOR_DEFAULTTONEAREST,
        MonitorFromPoint,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::core::PCWSTR;

    let edid_map = read_edid_map();
    let mut out = Vec::new();
    unsafe {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            .is_err()
            || path_count == 0
        {
            return read_monitors_edid();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
        .is_err()
        {
            return read_monitors_edid();
        }
        paths.truncate(path_count as usize);

        for path in &paths {
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            let has_target = DisplayConfigGetDeviceInfo(&mut target.header) == 0;

            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            let has_source = DisplayConfigGetDeviceInfo(&mut source.header) == 0;

            let friendly_ccd = if has_target {
                let len = target
                    .monitorFriendlyDeviceName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(target.monitorFriendlyDeviceName.len());
                String::from_utf16_lossy(&target.monitorFriendlyDeviceName[..len])
                    .trim()
                    .to_string()
            } else {
                String::new()
            };

            let dev_path_upper = if has_target {
                let len = target
                    .monitorDevicePath
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(target.monitorDevicePath.len());
                String::from_utf16_lossy(&target.monitorDevicePath[..len]).to_ascii_uppercase()
            } else {
                String::new()
            };

            let edid_meta = edid_map
                .iter()
                .find(|(k, _)| !dev_path_upper.is_empty() && dev_path_upper.contains(k.as_str()))
                .map(|(_, v)| v);

            let name_base = if !friendly_ccd.is_empty() {
                friendly_ccd
            } else if let Some(m) = edid_meta {
                if !m.friendly.is_empty() {
                    format!("{} [{}]", m.friendly, m.pnp_id)
                } else {
                    m.pnp_id.clone()
                }
            } else if has_source {
                let len = source
                    .viewGdiDeviceName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(source.viewGdiDeviceName.len());
                String::from_utf16_lossy(&source.viewGdiDeviceName[..len])
                    .trim()
                    .to_string()
            } else {
                "Display".to_string()
            };

            let mut label = if let Some(d) = edid_meta.and_then(|m| m.diag_inches) {
                format!("{name_base} ({d:.1}\")")
            } else {
                name_base
            };

            // Resolution, refresh rate, and DPI via GDI + HiDpi
            let mut details: Vec<String> = Vec::new();
            if has_source {
                let mut dm = DEVMODEW {
                    dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                    ..Default::default()
                };
                if EnumDisplaySettingsExW(
                    PCWSTR(source.viewGdiDeviceName.as_ptr()),
                    ENUM_CURRENT_SETTINGS,
                    &mut dm,
                    windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_FLAGS(0),
                )
                .as_bool()
                {
                    let w = dm.dmPelsWidth;
                    let h = dm.dmPelsHeight;
                    let hz = if path.targetInfo.refreshRate.Denominator > 0 {
                        let exact = path.targetInfo.refreshRate.Numerator as f64
                            / path.targetInfo.refreshRate.Denominator as f64;
                        exact.round() as u32
                    } else {
                        dm.dmDisplayFrequency
                    };
                    if w > 0 && h > 0 {
                        if hz > 0 {
                            details.push(format!("{w}×{h} @ {hz} Hz"));
                        } else {
                            details.push(format!("{w}×{h}"));
                        }
                    }
                    let pos = dm.Anonymous1.Anonymous2.dmPosition;
                    let hmon = MonitorFromPoint(
                        POINT {
                            x: pos.x + (w as i32) / 2,
                            y: pos.y + (h as i32) / 2,
                        },
                        MONITOR_DEFAULTTONEAREST,
                    );
                    let mut dpi_x = 96u32;
                    let mut dpi_y = 96u32;
                    if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                        && dpi_x >= 96
                    {
                        let pct = ((dpi_x as f32 / 96.0) * 100.0).round() as u32;
                        details.push(format!("{pct}%"));
                    }
                }
            }

            // HDR state via CCD advanced color info
            let mut color_info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut color_info.header) == 0 {
                // Bit 1 of Anonymous.value is advancedColorEnabled
                let enabled = (color_info.Anonymous.value & 0x2) != 0;
                if enabled {
                    details.push("HDR".to_string());
                }
            }

            if !details.is_empty() {
                label.push_str("  ");
                label.push_str(&details.join(" / "));
            }
            out.push(label);
        }
    }

    if out.is_empty() {
        return read_monitors_edid();
    }
    out
}

#[cfg(windows)]
fn read_monitors_edid() -> Vec<String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DICS_FLAG_GLOBAL, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, DIREG_DEV, SP_DEVINFO_DATA,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiOpenDevRegKey,
    };
    use windows::Win32::System::Registry::{KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegQueryValueExW};
    use windows::core::{GUID, PCWSTR, w};

    // GUID_DEVINTERFACE_MONITOR {E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}
    const GUID_DEVINTERFACE_MONITOR: GUID =
        GUID::from_u128(0xe6f07b5f_ee97_4a90_b076_33f57bf4eaa7);

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(
            Some(&GUID_DEVINTERFACE_MONITOR),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        ) else {
            return out;
        };

        let mut idx = 0u32;
        loop {
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(set, idx, &mut dev).is_err() {
                break;
            }
            idx += 1;
            let Ok(hkey) = SetupDiOpenDevRegKey(
                set,
                &dev,
                DICS_FLAG_GLOBAL.0,
                0,
                DIREG_DEV,
                KEY_READ.0,
            ) else {
                continue;
            };
            let mut edid = [0u8; 256];
            let mut len = edid.len() as u32;
            let mut kind = REG_VALUE_TYPE::default();
            let ok = RegQueryValueExW(
                hkey,
                w!("EDID"),
                None,
                Some(&mut kind),
                Some(edid.as_mut_ptr()),
                Some(&mut len),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            if ok && len >= 128 {
                if let Some(label) = parse_edid_label(&edid[..len as usize]) {
                    if seen.insert(label.clone()) {
                        out.push(label);
                    }
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

#[cfg(windows)]
fn parse_edid_label(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 {
        return None;
    }
    // Verify 8-byte EDID magic header
    if edid[0..8] != [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00] {
        return None;
    }
    // 3-letter PNP manufacturer ID packed into bytes 8..10 (big-endian 5-bit ASCII offset by 64)
    let mfr_bits = u16::from_be_bytes([edid[8], edid[9]]);
    let c1 = (((mfr_bits >> 10) & 0x1F) as u8).saturating_add(b'@') as char;
    let c2 = (((mfr_bits >> 5) & 0x1F) as u8).saturating_add(b'@') as char;
    let c3 = ((mfr_bits & 0x1F) as u8).saturating_add(b'@') as char;
    let prod_code = u16::from_le_bytes([edid[10], edid[11]]);
    let pnp_id = format!("{c1}{c2}{c3}{prod_code:04X}");

    // Scan the four 18-byte descriptor blocks (offsets 54, 72, 90, 108) for 0xFC Monitor Name
    let mut friendly = String::new();
    for offset in [54usize, 72, 90, 108] {
        if edid[offset] == 0 && edid[offset + 1] == 0 && edid[offset + 3] == 0xFC {
            let text_bytes = &edid[(offset + 5)..(offset + 18)];
            let raw: String = text_bytes
                .iter()
                .take_while(|&&b| b != 0x0A && b != 0x00)
                .map(|&b| b as char)
                .collect();
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                friendly = trimmed.to_string();
                break;
            }
        }
    }

    // Physical diagonal size: prefer exact mm from first Detailed Timing Descriptor (bytes 66..69),
    // fallback to basic display cm bytes (21, 22).
    let diag_inches = {
        let mut mm_w = 0u32;
        let mut mm_h = 0u32;
        if edid[54] != 0 || edid[55] != 0 {
            mm_w = u32::from(edid[66]) | (u32::from((edid[68] >> 4) & 0x0F) << 8);
            mm_h = u32::from(edid[67]) | (u32::from(edid[68] & 0x0F) << 8);
        }
        if mm_w >= 100 && mm_h >= 60 {
            let diag_mm = ((mm_w as f64).hypot(mm_h as f64)) / 25.4;
            Some(diag_mm)
        } else if edid[21] > 0 && edid[22] > 0 {
            let diag_cm = ((edid[21] as f64).hypot(edid[22] as f64)) / 2.54;
            Some(diag_cm)
        } else {
            None
        }
    };

    let base = if friendly.is_empty() {
        pnp_id
    } else {
        format!("{friendly} [{pnp_id}]")
    };
    match diag_inches {
        Some(d) if d >= 5.0 && d <= 120.0 => Some(format!("{base} ({d:.1}\")")),
        _ => Some(base),
    }
}

#[cfg(windows)]
fn read_hardware_audio_devices() -> Vec<String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_PRESENT, SP_DEVINFO_DATA, SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceInstanceIdW,
    };
    use windows::core::{GUID, PCWSTR};

    // GUID_DEVCLASS_MEDIA {4D36E96C-E325-11CE-BFC1-08002BE10318}
    const GUID_DEVCLASS_MEDIA: GUID = GUID::from_u128(0x4d36e96c_e325_11ce_bfc1_08002be10318);

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_MEDIA),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT,
        ) else {
            return out;
        };

        let mut idx = 0u32;
        loop {
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(set, idx, &mut dev).is_err() {
                break;
            }
            idx += 1;

            let mut id_buf = [0u16; 260];
            if SetupDiGetDeviceInstanceIdW(set, &dev, Some(&mut id_buf), None).is_err() {
                continue;
            }
            let id_len = id_buf.iter().position(|&c| c == 0).unwrap_or(id_buf.len());
            let inst_id = String::from_utf16_lossy(&id_buf[..id_len]).to_ascii_uppercase();
            // Include real hardware audio busses only (exclude ROOT\ virtual drivers & BTH* headsets)
            if !(inst_id.starts_with("HDAUDIO\\")
                || inst_id.starts_with("PCI\\")
                || inst_id.starts_with("USB\\")
                || inst_id.starts_with("INTELAUDIO\\")
                || inst_id.starts_with("DISPLAYAUDIO\\"))
            {
                continue;
            }

            let name = setup_reg_string(set, &dev, SPDRP_FRIENDLYNAME)
                .or_else(|| setup_reg_string(set, &dev, SPDRP_DEVICEDESC));
            if let Some(n) = name {
                if seen.insert(n.clone()) {
                    out.push(n);
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

#[cfg(windows)]
unsafe fn setup_reg_string(
    set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    dev: &windows::Win32::Devices::DeviceAndDriverInstallation::SP_DEVINFO_DATA,
    prop: windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY,
) -> Option<String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::SetupDiGetDeviceRegistryPropertyW;

    let mut buf = [0u8; 512];
    let mut required = 0u32;
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(set, dev, prop, None, Some(&mut buf), Some(&mut required))
            .is_ok()
    };
    if !ok || required < 2 {
        return None;
    }
    let words = (required as usize / 2).min(buf.len() / 2);
    let mut wide = Vec::with_capacity(words);
    for i in 0..words {
        let w = u16::from_le_bytes([buf[i * 2], buf[i * 2 + 1]]);
        if w == 0 {
            break;
        }
        wide.push(w);
    }
    let s = String::from_utf16_lossy(&wide).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_raw_inventory_without_panic() {
        let inv = collect_hardware_inventory();
        assert!(!inv.os_name.is_empty(), "os_name should not be empty");
        assert!(!inv.os_detail.is_empty(), "os_detail should not be empty");
    }
}

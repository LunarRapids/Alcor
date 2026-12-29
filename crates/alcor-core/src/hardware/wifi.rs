//! Native Windows WLAN API (`wlanapi.dll`) reader for Wi-Fi signal strength, RSSI, band,
//! channel, PHY generation, and negotiated link rates.
//!
//! Privacy & power discipline:
//! - Loaded lazily ONLY when an active `IF_TYPE_WIFI` adapter is present (0 overhead on
//!   Ethernet-only machines; `wlanapi.dll` is never even opened).
//! - Deliberately does NOT store or log SSID/BSSID strings so diagnostic logs can never leak
//!   the user's Wi-Fi network name.

use std::collections::HashMap;
use serde::{Deserialize, Serialize};

/// Live Wi-Fi radio telemetry for a connected wireless adapter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiInfo {
    /// Signal quality percentage (`0..=100`).
    pub signal_pct: u8,
    /// Estimated or driver-reported RSSI in dBm (typically `-100..=-30`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi_dbm: Option<i32>,
    /// Frequency band label: `"2.4 GHz"`, `"5 GHz"`, or `"6 GHz"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band: Option<String>,
    /// Wi-Fi channel number derived from center frequency in kHz.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u32>,
    /// Generation label: `"Wi-Fi 4"`, `"Wi-Fi 5"`, `"Wi-Fi 6"`, `"Wi-Fi 6E"`, `"Wi-Fi 7"`, etc.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phy_label: Option<String>,
    /// Negotiated receive link speed in Mbps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rx_rate_mbps: Option<u32>,
    /// Negotiated transmit link speed in Mbps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_rate_mbps: Option<u32>,
}

/// Converts a Wi-Fi center frequency in kHz into `(band_label, channel_number)`.
pub fn frequency_khz_to_band_channel(freq_khz: u32) -> (Option<&'static str>, Option<u32>) {
    let mhz = freq_khz / 1000;
    if mhz == 2484 {
        return (Some("2.4 GHz"), Some(14));
    }
    if (2412..=2472).contains(&mhz) {
        return (Some("2.4 GHz"), Some((mhz - 2407) / 5));
    }
    if (5150..=5895).contains(&mhz) {
        return (Some("5 GHz"), Some((mhz - 5000) / 5));
    }
    if mhz == 5935 {
        return (Some("6 GHz"), Some(2));
    }
    if (5955..=7115).contains(&mhz) {
        return (Some("6 GHz"), Some((mhz - 5950) / 5));
    }
    (None, None)
}

/// Maps Windows `DOT11_PHY_TYPE` + band into a concise user-facing Wi-Fi generation label.
pub fn phy_type_label(phy_type: u32, is_6ghz: bool) -> Option<&'static str> {
    match phy_type {
        4 => Some("802.11a"),
        5 => Some("802.11b"),
        6 => Some("802.11g"),
        7 => Some("Wi-Fi 4"),
        8 => Some("Wi-Fi 5"),
        9 => Some("802.11ad"),
        10 => Some(if is_6ghz { "Wi-Fi 6E" } else { "Wi-Fi 6" }),
        11 => Some("Wi-Fi 7"),
        _ => None,
    }
}

/// Estimates RSSI in dBm from Windows' 0..=100 `wlanSignalQuality` when direct RSSI is absent.
pub fn signal_pct_to_rssi(pct: u8) -> i32 {
    let clamped = i32::from(pct.min(100));
    -100 + clamped / 2
}

/// Queries live Wi-Fi details keyed by interface GUID (`{:032x}` lowercase hex, matching `NicInfo::history_guid`).
#[cfg(windows)]
pub fn query_wifi_by_guid() -> HashMap<String, WifiInfo> {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{GUID, PCSTR, w};

    const WLAN_INTF_OPCODE_CURRENT_CONNECTION: u32 = 7;
    const WLAN_INTF_OPCODE_CHANNEL_NUMBER: u32 = 8;
    // wlan_intf_opcode_msm_start (0x10000100) + 2 per Windows SDK wlanapi.h.
    const WLAN_INTF_OPCODE_RSSI: u32 = 0x1000_0102;
    const WLAN_INTERFACE_STATE_CONNECTED: u32 = 1;

    #[repr(C)]
    struct WlanInterfaceInfo {
        interface_guid: GUID,
        description: [u16; 256],
        state: u32,
    }

    #[repr(C)]
    struct WlanInterfaceInfoList {
        num_items: u32,
        index: u32,
        items: [WlanInterfaceInfo; 1],
    }

    #[repr(C)]
    struct Dot11Ssid {
        length: u32,
        ssid: [u8; 32],
    }

    #[repr(C)]
    struct WlanAssociationAttributes {
        dot11_ssid: Dot11Ssid,
        dot11_bss_type: u32,
        dot11_bssid: [u8; 6],
        _pad: [u8; 2],
        dot11_phy_type: u32,
        phy_index: u32,
        signal_quality: u32,
        rx_rate: u32,
        tx_rate: u32,
    }

    #[repr(C)]
    struct WlanSecurityAttributes {
        security_enabled: i32,
        one_x_enabled: i32,
        auth_algo: u32,
        cipher_algo: u32,
    }

    #[repr(C)]
    struct WlanConnectionAttributes {
        state: u32,
        connection_mode: u32,
        profile_name: [u16; 256],
        assoc: WlanAssociationAttributes,
        security: WlanSecurityAttributes,
    }

    #[repr(C)]
    struct WlanBssEntry {
        dot11_ssid: Dot11Ssid,
        phy_id: u32,
        dot11_bssid: [u8; 6],
        _pad0: [u8; 2],
        dot11_bss_type: u32,
        dot11_bss_phy_type: u32,
        rssi: i32,
        link_quality: u32,
        in_reg_domain: u8,
        _pad1: u8,
        beacon_period: u16,
        timestamp: u64,
        host_timestamp: u64,
        capability_info: u16,
        ch_center_freq_khz: u32,
        rate_set_length: u32,
        rate_set: [u16; 126],
        ie_offset: u32,
        ie_size: u32,
    }

    #[repr(C)]
    struct WlanBssList {
        total_size: u32,
        num_items: u32,
        entries: [WlanBssEntry; 1],
    }

    type WlanOpenHandleFn = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
    type WlanCloseHandleFn = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
    type WlanEnumInterfacesFn =
        unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WlanInterfaceInfoList) -> u32;
    type WlanQueryInterfaceFn = unsafe extern "system" fn(
        HANDLE,
        *const GUID,
        u32,
        *const c_void,
        *mut u32,
        *mut *mut c_void,
        *mut u32,
    ) -> u32;
    type WlanGetNetworkBssListFn = unsafe extern "system" fn(
        HANDLE,
        *const GUID,
        *const Dot11Ssid,
        u32,
        i32,
        *const c_void,
        *mut *mut WlanBssList,
    ) -> u32;
    type WlanFreeMemoryFn = unsafe extern "system" fn(*mut c_void);

    struct Procs {
        open: WlanOpenHandleFn,
        close: WlanCloseHandleFn,
        enum_if: WlanEnumInterfacesFn,
        query: WlanQueryInterfaceFn,
        get_bss: Option<WlanGetNetworkBssListFn>,
        free: WlanFreeMemoryFn,
    }

    static PROCS: OnceLock<Option<Procs>> = OnceLock::new();
    let Some(procs) = PROCS
        .get_or_init(|| unsafe {
            let hmod = LoadLibraryW(w!("wlanapi.dll")).ok()?;
            let get_bss = GetProcAddress(hmod, PCSTR(c"WlanGetNetworkBssList".as_ptr().cast()))
                .map(|p| std::mem::transmute::<_, WlanGetNetworkBssListFn>(p));
            Some(Procs {
                open: std::mem::transmute(GetProcAddress(
                    hmod,
                    PCSTR(c"WlanOpenHandle".as_ptr().cast()),
                )?),
                close: std::mem::transmute(GetProcAddress(
                    hmod,
                    PCSTR(c"WlanCloseHandle".as_ptr().cast()),
                )?),
                enum_if: std::mem::transmute(GetProcAddress(
                    hmod,
                    PCSTR(c"WlanEnumInterfaces".as_ptr().cast()),
                )?),
                query: std::mem::transmute(GetProcAddress(
                    hmod,
                    PCSTR(c"WlanQueryInterface".as_ptr().cast()),
                )?),
                get_bss,
                free: std::mem::transmute(GetProcAddress(
                    hmod,
                    PCSTR(c"WlanFreeMemory".as_ptr().cast()),
                )?),
            })
        })
        .as_ref()
    else {
        return HashMap::new();
    };

    let mut negotiated = 0u32;
    let mut handle = HANDLE::default();
    if unsafe { (procs.open)(2, std::ptr::null(), &mut negotiated, &mut handle) } != 0 {
        return HashMap::new();
    }

    let mut out = HashMap::new();
    let mut list_ptr: *mut WlanInterfaceInfoList = std::ptr::null_mut();
    if unsafe { (procs.enum_if)(handle, std::ptr::null(), &mut list_ptr) } == 0
        && !list_ptr.is_null()
    {
        let count = unsafe { (*list_ptr).num_items } as usize;
        let items =
            unsafe { std::slice::from_raw_parts((*list_ptr).items.as_ptr(), count.min(64)) };
        for item in items {
            if item.state != WLAN_INTERFACE_STATE_CONNECTED {
                continue;
            }
            let guid = item.interface_guid;
            let key = format!("{:032x}", guid.to_u128());

            // Query current connection attributes (signal %, rx/tx kbps, PHY type).
            let mut data_size = 0u32;
            let mut data_ptr: *mut c_void = std::ptr::null_mut();
            let mut opcode_val = 0u32;
            if unsafe {
                (procs.query)(
                    handle,
                    &guid,
                    WLAN_INTF_OPCODE_CURRENT_CONNECTION,
                    std::ptr::null(),
                    &mut data_size,
                    &mut data_ptr,
                    &mut opcode_val,
                )
            } != 0
                || data_ptr.is_null()
                || (data_size as usize) < std::mem::size_of::<WlanConnectionAttributes>()
            {
                if !data_ptr.is_null() {
                    unsafe { (procs.free)(data_ptr) };
                }
                continue;
            }
            let conn = unsafe { &*(data_ptr as *const WlanConnectionAttributes) };
            let signal_pct = conn.assoc.signal_quality.min(100) as u8;
            let rx_rate_mbps = (conn.assoc.rx_rate > 0 && conn.assoc.rx_rate < u32::MAX)
                .then(|| conn.assoc.rx_rate.saturating_add(500) / 1000);
            let tx_rate_mbps = (conn.assoc.tx_rate > 0 && conn.assoc.tx_rate < u32::MAX)
                .then(|| conn.assoc.tx_rate.saturating_add(500) / 1000);
            let phy_raw = conn.assoc.dot11_phy_type;
            let active_bssid = conn.assoc.dot11_bssid;
            let active_ssid = Dot11Ssid {
                length: conn.assoc.dot11_ssid.length,
                ssid: conn.assoc.dot11_ssid.ssid,
            };
            let active_bss_type = conn.assoc.dot11_bss_type;
            let sec_enabled = conn.security.security_enabled;
            unsafe { (procs.free)(data_ptr) };

            // Prefer exact center frequency from WlanGetNetworkBssList filtered to the
            // active SSID so dense environments never truncate before `active_bssid`
            // and 6 GHz channels classify accurately as 6 GHz / Wi-Fi 6E.
            let mut bss_band_ch: (Option<&'static str>, Option<u32>) = (None, None);
            if let Some(get_bss) = procs.get_bss {
                let mut bss_ptr: *mut WlanBssList = std::ptr::null_mut();
                let ssid_arg = if active_ssid.length > 0 && active_ssid.length <= 32 {
                    &raw const active_ssid
                } else {
                    std::ptr::null()
                };
                if unsafe {
                    get_bss(
                        handle,
                        &guid,
                        ssid_arg,
                        active_bss_type,
                        sec_enabled,
                        std::ptr::null(),
                        &mut bss_ptr,
                    )
                } == 0
                    && !bss_ptr.is_null()
                {
                    let total_size = unsafe { (*bss_ptr).total_size } as usize;
                    let num_items = unsafe { (*bss_ptr).num_items } as usize;
                    let header_sz = std::mem::offset_of!(WlanBssList, entries);
                    let entry_sz = std::mem::size_of::<WlanBssEntry>();
                    let safe_count = if total_size >= header_sz {
                        num_items.min((total_size - header_sz) / entry_sz).min(256)
                    } else {
                        0
                    };
                    let entries =
                        unsafe { std::slice::from_raw_parts((*bss_ptr).entries.as_ptr(), safe_count) };
                    if let Some(matched) = entries.iter().find(|e| e.dot11_bssid == active_bssid) {
                        bss_band_ch = frequency_khz_to_band_channel(matched.ch_center_freq_khz);
                    }
                    unsafe { (procs.free)(bss_ptr.cast()) };
                }
            }

            // Query channel number as fallback when BSS list does not return a frequency match.
            let mut ch_size = 0u32;
            let mut ch_ptr: *mut c_void = std::ptr::null_mut();
            let mut ch_op = 0u32;
            let fallback_channel = if bss_band_ch.1.is_none()
                && unsafe {
                    (procs.query)(
                        handle,
                        &guid,
                        WLAN_INTF_OPCODE_CHANNEL_NUMBER,
                        std::ptr::null(),
                        &mut ch_size,
                        &mut ch_ptr,
                        &mut ch_op,
                    )
                } == 0
                && !ch_ptr.is_null()
                && ch_size >= 4
            {
                let ch = unsafe { *(ch_ptr as *const u32) };
                unsafe { (procs.free)(ch_ptr) };
                (ch > 0 && ch <= 233).then_some(ch)
            } else {
                if !ch_ptr.is_null() {
                    unsafe { (procs.free)(ch_ptr) };
                }
                None
            };
            let channel = bss_band_ch.1.or(fallback_channel);

            // Query direct RSSI in dBm (falls back to signal_pct_to_rssi).
            let mut rssi_size = 0u32;
            let mut rssi_ptr: *mut c_void = std::ptr::null_mut();
            let mut rssi_op = 0u32;
            let rssi_dbm = if unsafe {
                (procs.query)(
                    handle,
                    &guid,
                    WLAN_INTF_OPCODE_RSSI,
                    std::ptr::null(),
                    &mut rssi_size,
                    &mut rssi_ptr,
                    &mut rssi_op,
                )
            } == 0
                && !rssi_ptr.is_null()
                && rssi_size >= 4
            {
                let rssi = unsafe { *(rssi_ptr as *const i32) };
                unsafe { (procs.free)(rssi_ptr) };
                (-120..=-10).contains(&rssi).then_some(rssi)
            } else {
                if !rssi_ptr.is_null() {
                    unsafe { (procs.free)(rssi_ptr) };
                }
                None
            }
            .or_else(|| Some(signal_pct_to_rssi(signal_pct)));

            let band = bss_band_ch
                .0
                .map(str::to_owned)
                .or_else(|| {
                    channel.and_then(|ch| {
                        if (1..=14).contains(&ch) {
                            Some("2.4 GHz".to_owned())
                        } else if (32..=177).contains(&ch) {
                            Some("5 GHz".to_owned())
                        } else {
                            Some("6 GHz".to_owned())
                        }
                    })
                });
            let is_6ghz = band.as_deref() == Some("6 GHz");
            let phy_label = phy_type_label(phy_raw, is_6ghz).map(str::to_owned);

            out.insert(
                key,
                WifiInfo {
                    signal_pct,
                    rssi_dbm,
                    band,
                    channel,
                    phy_label,
                    rx_rate_mbps,
                    tx_rate_mbps,
                },
            );
        }
        unsafe { (procs.free)(list_ptr.cast()) };
    }
    unsafe {
        let _ = (procs.close)(handle, std::ptr::null());
    }
    out
}

#[cfg(not(windows))]
pub fn query_wifi_by_guid() -> HashMap<String, WifiInfo> {
    HashMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_frequencies_and_phy_generations_cleanly() {
        assert_eq!(frequency_khz_to_band_channel(2_437_000), (Some("2.4 GHz"), Some(6)));
        assert_eq!(frequency_khz_to_band_channel(5_180_000), (Some("5 GHz"), Some(36)));
        assert_eq!(frequency_khz_to_band_channel(6_115_000), (Some("6 GHz"), Some(33)));
        assert_eq!(phy_type_label(8, false), Some("Wi-Fi 5"));
        assert_eq!(phy_type_label(10, false), Some("Wi-Fi 6"));
        assert_eq!(phy_type_label(10, true), Some("Wi-Fi 6E"));
        assert_eq!(phy_type_label(11, true), Some("Wi-Fi 7"));
        assert_eq!(signal_pct_to_rssi(80), -60);
    }
}

//! On-demand Windows kernel pool tag attribution (`SystemPoolTagInformation`).
//!
//! Queried lazily only when a kernel nonpaged pool leak triggers or when
//! exporting a diagnostic archive — never on the steady-state 1 Hz sampler tick.

use serde::{Deserialize, Serialize};

/// Snapshot of one Windows kernel pool tag's current allocation footprint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PoolTagUsage {
    /// Four-character ASCII pool tag (trimmed of trailing spaces when printable).
    pub tag: String,
    /// Nonpaged pool bytes currently allocated under this tag.
    pub nonpaged_bytes: u64,
    /// Paged pool bytes currently allocated under this tag.
    pub paged_bytes: u64,
    /// Net active nonpaged allocations (`allocs - frees`, saturating).
    pub live_allocs: u32,
    /// Well-known Windows subsystem or driver family when recognizable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

/// Formats a raw 4-byte Windows pool tag into a printable label.
pub(crate) fn format_pool_tag(raw: [u8; 4]) -> String {
    if raw.iter().all(|&b| b == 0 || b == b' ') {
        return format!("0x{:08X}", u32::from_le_bytes(raw));
    }
    let s: String = raw
        .iter()
        .map(|&b| {
            if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '?'
            }
        })
        .collect();
    let trimmed = s.trim_end();
    if trimmed.is_empty() {
        s
    } else {
        trimmed.to_owned()
    }
}

/// Maps common Windows kernel and driver pool tags to a short technical owner hint.
pub(crate) fn known_tag_component(tag: &str) -> Option<&'static str> {
    let lower = tag.to_ascii_lowercase();
    match tag {
        "NDnd" | "Ndis" | "NNet" | "NDfa" | "NDco" | "NDdb" | "NDpp" | "NDpk" => {
            Some("NDIS Network")
        }
        "TcpE" | "TcpC" | "TcpL" | "UdpA" | "InPa" | "AfdC" | "AfdE" | "AfdB" | "WfpM"
        | "AleE" | "NetB" | "Tdx " | "Tdx" => Some("TCP/IP & Winsock"),
        "MmCm" | "MmSt" | "MmCi" | "MmCa" | "MmAc" | "MmLd" | "MmRe" | "Vad " | "Vad"
        | "VadS" | "VadF" => Some("Windows Memory Manager"),
        "Irp" | "File" | "Io  " | "Io" | "IoNm" | "Icp " | "Icp" | "Mdl " | "Mdl" => {
            Some("Windows I/O Manager")
        }
        "Ntfs" | "Ntff" | "NtfF" | "Ntfn" | "Ntfx" | "NtfC" | "Ntf0" => Some("NTFS File System"),
        "FMic" | "FMfn" | "FMsl" | "FMcr" | "FMvo" | "FltM" => Some("File System Filter Manager"),
        "CM31" | "CM25" | "CM16" | "CMVa" | "CMNb" | "CMAl" => Some("Windows Registry"),
        "Thre" | "Proc" | "Toke" | "Mutx" | "Even" | "Sema" | "ObNm" | "ObDi" | "Alpc" => {
            Some("Windows Kernel Object")
        }
        "EtwB" | "EtwR" | "EtwG" | "EtwQ" | "EtwD" => Some("ETW Event Tracing"),
        "DxgK" | "VidM" | "ViMm" | "VioM" | "DXGK" => Some("DirectX Graphics Kernel"),
        "Wdf0" | "WdfL" | "FxDr" | "Kmdf" => Some("Windows Driver Framework (WDF)"),
        "WdFl" | "WdNw" | "MpFl" | "MpEv" => Some("Windows Defender"),
        "ACPI" | "Acpi" | "Pci " | "Pci" | "Pnp " | "Pnp" => Some("ACPI / PCI / PnP"),
        "Hda " | "Hda" | "Port" | "HdAu" | "KS  " | "KS" => Some("HD Audio / Kernel Streaming"),
        _ => {
            if lower.starts_with("nv") {
                Some("NVIDIA Driver")
            } else if lower.starts_with("amd") || lower.starts_with("ati") {
                Some("AMD Driver")
            } else if lower.starts_with("igd") || lower.starts_with("igfx") {
                Some("Intel Graphics Driver")
            } else if lower.starts_with("rtk") || lower.starts_with("rtl") {
                Some("Realtek Driver")
            } else if lower.starts_with("klr") || lower.starts_with("e22") || lower.starts_with("bwc") {
                Some("Killer Network Driver")
            } else if lower.starts_with("usb") || lower.starts_with("xhc") || lower.starts_with("hid") {
                Some("USB / HID Driver")
            } else if lower.starts_with("nd") {
                Some("NDIS Network")
            } else if lower.starts_with("dxg") {
                Some("DirectX Graphics Kernel")
            } else if lower.starts_with("wfp") || lower.starts_with("afd") || lower.starts_with("tcp") {
                Some("TCP/IP & Winsock")
            } else if lower.starts_with("fm") {
                Some("File System Filter Manager")
            } else if lower.starts_with("ntf") {
                Some("NTFS File System")
            } else if lower.starts_with("etw") {
                Some("ETW Event Tracing")
            } else if lower.starts_with("cm") {
                Some("Windows Registry")
            } else {
                None
            }
        }
    }
}

/// Returns up to `limit` kernel pool tags ranked by current nonpaged pool usage descending.
///
/// Works under standard user privileges on Windows 10/11 via `NtQuerySystemInformation(22)`.
/// Returns an empty list on non-Windows or if the OS rejects the query.
#[cfg(windows)]
pub fn top_nonpaged_pool_tags(limit: usize) -> Vec<PoolTagUsage> {
    use std::cmp::Reverse;
    use std::mem::{offset_of, size_of};

    use crate::nt::{SYSTEM_POOLTAG_INFORMATION, query_system_information};
    use crate::util::AlignedBuf;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SystemPoolTag {
        tag: [u8; 4],
        paged_allocs: u32,
        paged_frees: u32,
        paged_used: usize,
        non_paged_allocs: u32,
        non_paged_frees: u32,
        non_paged_used: usize,
    }

    #[repr(C)]
    struct SystemPoolTagInfoHeader {
        count: u32,
        first: SystemPoolTag,
    }

    #[cfg(target_pointer_width = "64")]
    const _: () = {
        assert!(size_of::<SystemPoolTag>() == 40);
        assert!(offset_of!(SystemPoolTagInfoHeader, first) == 8);
    };

    if limit == 0 {
        return Vec::new();
    }

    let mut buf = AlignedBuf::with_capacity(128 * 1024);
    let written = match query_system_information(SYSTEM_POOLTAG_INFORMATION, &mut buf) {
        Ok(n) => n,
        Err(_) => return Vec::new(),
    };
    let entries_offset = offset_of!(SystemPoolTagInfoHeader, first);
    let entry_size = size_of::<SystemPoolTag>();
    if written < entries_offset || buf.len() < entries_offset {
        return Vec::new();
    }
    // SAFETY: `AlignedBuf` is 8-byte aligned and we bounds-checked the header.
    let count = unsafe { *(buf.as_ptr() as *const u32) } as usize;
    let avail = (written.min(buf.len()) - entries_offset) / entry_size;
    let n = count.min(avail);
    if n == 0 {
        return Vec::new();
    }

    // SAFETY: `entries_offset` is properly aligned for `SystemPoolTag` and `n` fits in `buf`.
    let slice = unsafe {
        std::slice::from_raw_parts(
            buf.as_ptr().add(entries_offset) as *const SystemPoolTag,
            n,
        )
    };

    let mut ranked: Vec<&SystemPoolTag> = slice
        .iter()
        .filter(|entry| entry.non_paged_used > 0)
        .collect();
    if ranked.len() > limit {
        ranked.select_nth_unstable_by_key(limit, |e| Reverse(e.non_paged_used));
        ranked.truncate(limit);
    }
    ranked.sort_unstable_by_key(|e| (Reverse(e.non_paged_used), e.tag));

    ranked
        .into_iter()
        .map(|entry| {
            let tag = format_pool_tag(entry.tag);
            let component = known_tag_component(&tag).map(str::to_owned);
            PoolTagUsage {
                tag,
                nonpaged_bytes: entry.non_paged_used as u64,
                paged_bytes: entry.paged_used as u64,
                live_allocs: entry.non_paged_allocs.saturating_sub(entry.non_paged_frees),
                component,
            }
        })
        .collect()
}

#[cfg(not(windows))]
pub fn top_nonpaged_pool_tags(_limit: usize) -> Vec<PoolTagUsage> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_printable_and_binary_pool_tags() {
        assert_eq!(format_pool_tag(*b"NDnd"), "NDnd");
        assert_eq!(format_pool_tag(*b"Irp "), "Irp");
        assert_eq!(format_pool_tag([0, 0, 0, 0]), "0x00000000");
        assert_eq!(format_pool_tag([0x41, 0x01, 0x42, b' ']), "A?B");
    }

    #[test]
    fn identifies_known_driver_and_kernel_tags() {
        assert_eq!(known_tag_component("NDnd"), Some("NDIS Network"));
        assert_eq!(known_tag_component("nvld"), Some("NVIDIA Driver"));
        assert_eq!(known_tag_component("KlrN"), Some("Killer Network Driver"));
        assert_eq!(known_tag_component("DxgK"), Some("DirectX Graphics Kernel"));
        assert_eq!(known_tag_component("Zzz1"), None);
    }

    #[cfg(windows)]
    #[test]
    fn live_query_returns_ranked_nonpaged_pool_tags() {
        let tags = top_nonpaged_pool_tags(5);
        assert!(!tags.is_empty(), "SystemPoolTagInformation should return tags on Windows");
        assert!(tags.len() <= 5);
        assert!(tags[0].nonpaged_bytes > 0);
        for pair in tags.windows(2) {
            assert!(pair[0].nonpaged_bytes >= pair[1].nonpaged_bytes);
        }
    }
}

use libloading::Library;
use windows::Win32::Foundation::{LUID, POINT, RECT};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_OUTPUT_DESC,
    IDXGIAdapter1, IDXGIFactory1, IDXGIOutput,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, MFT_REGISTER_TYPE_INFO,
    MFTEnumEx, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::PWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Intel,
    Nvidia,
    Amd,
    Other,
}

impl GpuVendor {
    pub fn mft_vendor_tag(self) -> &'static str {
        match self {
            GpuVendor::Nvidia => "VEN_10DE",
            GpuVendor::Intel => "VEN_8086",
            GpuVendor::Amd => "VEN_1002",
            GpuVendor::Other => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    Av1,
    Hevc,
    H264,
}

impl VideoCodec {
    pub fn display_name(self) -> &'static str {
        match self {
            VideoCodec::Av1 => "AV1",
            VideoCodec::Hevc => "HEVC",
            VideoCodec::H264 => "H.264",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SelectedCaptureTarget {
    pub adapter_luid: LUID,
    pub adapter_name: String,
    pub vendor: GpuVendor,
    pub vendor_id: u32,
    pub device_id: u32,
    pub output_index: u32,
    pub adapter_index: u32,
    pub device_name: String,
    pub monitor_rect: RECT,
}

fn decode_wide_z(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Returns the Win32 GDI device name (e.g. `\\.\DISPLAY1`) of the current primary display.
pub fn current_primary_device_name() -> Option<String> {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, (&mut info as *mut MONITORINFOEXW).cast()).as_bool() {
            let name = decode_wide_z(&info.szDevice);
            if !name.is_empty() {
                return Some(name);
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub enum AdmissionResult {
    Supported {
        target: SelectedCaptureTarget,
        codec: VideoCodec,
        backend_label: String,
    },
    Unsupported {
        adapter_name: String,
        reason: String,
    },
}

pub const UNSUPPORTED_GPU_MESSAGE: &str = "当前显卡不支持低开销硬件编码";

/// Finds the IDXGIOutput currently displaying the target monitor (foreground window or primary),
/// and binds directly to its owning Adapter LUID (true zero-copy, never wakes dGPU on iGPU screen).
pub fn resolve_capture_target(
    prefer_foreground_monitor: bool,
) -> anyhow::Result<SelectedCaptureTarget> {
    unsafe {
        let target_hmon: HMONITOR = if prefer_foreground_monitor {
            let fg = GetForegroundWindow();
            if !fg.0.is_null() {
                MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY)
            } else {
                MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
            }
        } else {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
        };

        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut fallback: Option<SelectedCaptureTarget> = None;

        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            let desc: DXGI_ADAPTER_DESC1 = adapter.GetDesc1()?;
            if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                adapter_idx += 1;
                continue;
            }
            let name = decode_wide_z(&desc.Description);
            let vendor = match desc.VendorId {
                0x8086 => GpuVendor::Intel,
                0x10DE => GpuVendor::Nvidia,
                0x1002 => GpuVendor::Amd,
                _ => GpuVendor::Other,
            };

            let mut out_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(out_idx) {
                if let Ok(odesc) = output.GetDesc() {
                    let cand = SelectedCaptureTarget {
                        adapter_luid: desc.AdapterLuid,
                        adapter_name: name.clone(),
                        vendor,
                        vendor_id: desc.VendorId,
                        device_id: desc.DeviceId,
                        output_index: out_idx,
                        adapter_index: adapter_idx,
                        device_name: decode_wide_z(&odesc.DeviceName),
                        monitor_rect: odesc.DesktopCoordinates,
                    };
                    if odesc.Monitor == target_hmon {
                        return Ok(cand);
                    }
                    if fallback.is_none() {
                        fallback = Some(cand);
                    }
                }
                out_idx += 1;
            }
            adapter_idx += 1;
        }

        fallback.ok_or_else(|| anyhow::anyhow!("未找到可用的显示器输出设备"))
    }
}

/// Resolves the DXGI capture target matching a specific GDI display device name
/// (e.g. `\\.\DISPLAY2`), binding directly to the GPU driving that display.
pub fn resolve_capture_target_by_device(
    device_name: &str,
) -> anyhow::Result<SelectedCaptureTarget> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            let desc: DXGI_ADAPTER_DESC1 = adapter.GetDesc1()?;
            if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                adapter_idx += 1;
                continue;
            }
            let name = decode_wide_z(&desc.Description);
            let vendor = match desc.VendorId {
                0x8086 => GpuVendor::Intel,
                0x10DE => GpuVendor::Nvidia,
                0x1002 => GpuVendor::Amd,
                _ => GpuVendor::Other,
            };
            let mut out_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(out_idx) {
                if let Ok(odesc) = output.GetDesc() {
                    let out_dev = decode_wide_z(&odesc.DeviceName);
                    if out_dev.eq_ignore_ascii_case(device_name) {
                        return Ok(SelectedCaptureTarget {
                            adapter_luid: desc.AdapterLuid,
                            adapter_name: name,
                            vendor,
                            vendor_id: desc.VendorId,
                            device_id: desc.DeviceId,
                            output_index: out_idx,
                            adapter_index: adapter_idx,
                            device_name: out_dev,
                            monitor_rect: odesc.DesktopCoordinates,
                        });
                    }
                }
                out_idx += 1;
            }
            adapter_idx += 1;
        }
        anyhow::bail!("未找到指定显示器: {device_name}")
    }
}

pub fn probe_hardware_encoder_admission_for_device(device_name: &str) -> AdmissionResult {
    let target = match resolve_capture_target_by_device(device_name) {
        Ok(t) => t,
        Err(e) => {
            return AdmissionResult::Unsupported {
                adapter_name: "Unknown".to_string(),
                reason: format!("{} ({})", UNSUPPORTED_GPU_MESSAGE, e),
            };
        }
    };
    evaluate_target_admission(target)
}

pub fn probe_hardware_encoder_admission(prefer_foreground_monitor: bool) -> AdmissionResult {
    let target = match resolve_capture_target(prefer_foreground_monitor) {
        Ok(t) => t,
        Err(e) => {
            return AdmissionResult::Unsupported {
                adapter_name: "Unknown".to_string(),
                reason: format!("{} ({})", UNSUPPORTED_GPU_MESSAGE, e),
            };
        }
    };

    evaluate_target_admission(target)
}

pub fn evaluate_target_admission(target: SelectedCaptureTarget) -> AdmissionResult {
    let upper = target.adapter_name.to_uppercase();

    match target.vendor {
        GpuVendor::Nvidia => {
            // GT 1030, GT 710/730, MX110..MX570 (omit NVENC)
            let is_blocked_name = upper.contains("GT 1030")
                || upper.contains("GT 710")
                || upper.contains("GT 730")
                || upper.contains("MX1")
                || upper.contains("MX2")
                || upper.contains("MX3")
                || upper.contains("MX4")
                || upper.contains("MX5");
            let is_blocked_dev = matches!(
                target.device_id,
                0x1D01 | 0x1D10..=0x1D56 | 0x1F97 | 0x1F98 | 0x1F9F
            );
            if is_blocked_name || is_blocked_dev {
                return AdmissionResult::Unsupported {
                    adapter_name: target.adapter_name,
                    reason: UNSUPPORTED_GPU_MESSAGE.to_string(),
                };
            }

            let prefers_av1 = upper.contains("RTX 40")
                || upper.contains("RTX 50")
                || (target.device_id >= 0x2680
                    && !upper.contains("RTX 30")
                    && !upper.contains("RTX 20"));

            if prefers_av1 && has_hw_mft_for_vendor(GpuVendor::Nvidia, VideoCodec::Av1) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::Av1,
                    backend_label: "NVENC AV1".to_string(),
                };
            }
            if has_hw_mft_for_vendor(GpuVendor::Nvidia, VideoCodec::Hevc) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::Hevc,
                    backend_label: "NVENC HEVC".to_string(),
                };
            }
            if has_hw_mft_for_vendor(GpuVendor::Nvidia, VideoCodec::H264) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::H264,
                    backend_label: "NVENC H.264".to_string(),
                };
            }
        }
        GpuVendor::Amd => {
            let is_blocked_name = upper.contains("6400") || upper.contains("6500");
            let is_blocked_dev = matches!(target.device_id, 0x7424 | 0x743F);
            if is_blocked_name || is_blocked_dev {
                return AdmissionResult::Unsupported {
                    adapter_name: target.adapter_name,
                    reason: UNSUPPORTED_GPU_MESSAGE.to_string(),
                };
            }

            let prefers_av1 = upper.contains("7600")
                || upper.contains("7700")
                || upper.contains("7800")
                || upper.contains("7900")
                || upper.contains("9070")
                || upper.contains("780M")
                || upper.contains("880M")
                || upper.contains("890M")
                || matches!(target.device_id, 0x7440..=0x75FF | 0x15BF | 0x15C8 | 0x150E);

            if prefers_av1 && has_hw_mft_for_vendor(GpuVendor::Amd, VideoCodec::Av1) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::Av1,
                    backend_label: "AMD AMF AV1".to_string(),
                };
            }
            if has_hw_mft_for_vendor(GpuVendor::Amd, VideoCodec::Hevc) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::Hevc,
                    backend_label: "AMD AMF HEVC".to_string(),
                };
            }
            if has_hw_mft_for_vendor(GpuVendor::Amd, VideoCodec::H264) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::H264,
                    backend_label: "AMD AMF H.264".to_string(),
                };
            }
        }
        GpuVendor::Intel => {
            let gen_prefix = target.device_id >> 8;
            let is_too_old = matches!(gen_prefix, 0x01 | 0x04 | 0x0A | 0x0D | 0x16 | 0x19);
            if is_too_old {
                return AdmissionResult::Unsupported {
                    adapter_name: target.adapter_name,
                    reason: UNSUPPORTED_GPU_MESSAGE.to_string(),
                };
            }

            let prefers_av1 =
                upper.contains("ARC") || matches!(gen_prefix, 0x56 | 0x7D | 0x64 | 0xB0 | 0xE2);

            if prefers_av1 && has_hw_mft_for_vendor(GpuVendor::Intel, VideoCodec::Av1) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::Av1,
                    backend_label: "Intel QSV AV1".to_string(),
                };
            }
            if has_hw_mft_for_vendor(GpuVendor::Intel, VideoCodec::Hevc) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::Hevc,
                    backend_label: "Intel QSV HEVC".to_string(),
                };
            }
            if has_hw_mft_for_vendor(GpuVendor::Intel, VideoCodec::H264) {
                return AdmissionResult::Supported {
                    target,
                    codec: VideoCodec::H264,
                    backend_label: "Intel QSV H.264".to_string(),
                };
            }
        }
        GpuVendor::Other => {}
    }

    AdmissionResult::Unsupported {
        adapter_name: target.adapter_name,
        reason: UNSUPPORTED_GPU_MESSAGE.to_string(),
    }
}

#[allow(dead_code)]
fn dll_exists(name: &str) -> bool {
    unsafe { Library::new(name).is_ok() }
}

/// Enumerates ONLY genuine hardware-accelerated (including async) Media Foundation encoder MFTs
/// matching `vendor` (`VEN_10DE` / `VEN_8086` / `VEN_1002`), rejecting software/emulated MFTs.
pub fn enumerate_vendor_hw_mfts(vendor: GpuVendor, codec: VideoCodec) -> Vec<IMFActivate> {
    let tag = vendor.mft_vendor_tag();
    if tag.is_empty() {
        return Vec::new();
    }
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    struct MfGuard(bool);
    impl Drop for MfGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    let _ = windows::Win32::Media::MediaFoundation::MFShutdown();
                }
            }
        }
    }
    unsafe {
        let _com = ComGuard(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok());
        let _mf = MfGuard(
            windows::Win32::Media::MediaFoundation::MFStartup(
                windows::Win32::Media::MediaFoundation::MF_VERSION,
                windows::Win32::Media::MediaFoundation::MFSTARTUP_LITE,
            )
            .is_ok(),
        );
        let output_type = MFT_REGISTER_TYPE_INFO {
            guidMajorType: windows::Win32::Media::MediaFoundation::MFMediaType_Video,
            guidSubtype: match codec {
                VideoCodec::Av1 => MFVideoFormat_AV1,
                VideoCodec::Hevc => MFVideoFormat_HEVC,
                VideoCodec::H264 => MFVideoFormat_H264,
            },
        };
        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        let ok = MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&output_type),
            &mut activates,
            &mut count,
        )
        .is_ok();

        let mut matched = Vec::new();
        if ok && !activates.is_null() {
            let slice = std::slice::from_raw_parts_mut(activates, count as usize);
            for item in slice {
                if let Some(act) = item.take() {
                    let mut pw = PWSTR::null();
                    let mut cch = 0u32;
                    let ven_match = if act
                        .GetAllocatedString(
                            &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute,
                            &mut pw,
                            &mut cch,
                        )
                        .is_ok()
                        && !pw.0.is_null()
                    {
                        let s = String::from_utf16_lossy(std::slice::from_raw_parts(
                            pw.0,
                            cch as usize,
                        ));
                        CoTaskMemFree(Some(pw.0 as *const _));
                        s.to_uppercase().contains(tag)
                    } else {
                        false
                    };
                    if ven_match {
                        matched.push(act);
                    }
                }
            }
            CoTaskMemFree(Some(activates as *const _));
        }
        matched
    }
}

fn has_hw_mft_for_vendor(vendor: GpuVendor, codec: VideoCodec) -> bool {
    !enumerate_vendor_hw_mfts(vendor, codec).is_empty()
}

pub fn get_adapter_by_index(adapter_index: u32) -> anyhow::Result<IDXGIAdapter1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        Ok(factory.EnumAdapters1(adapter_index)?)
    }
}

pub fn get_output_by_indices(adapter_index: u32, output_index: u32) -> anyhow::Result<IDXGIOutput> {
    let adapter = get_adapter_by_index(adapter_index)?;
    unsafe { Ok(adapter.EnumOutputs(output_index)?) }
}

/// Re-resolves a DXGI output by stable `(adapter_luid, device_name)` so desktop duplication
/// stays locked to the originally captured monitor even when Windows reindexes DXGI outputs
/// after a primary-display switch.
pub fn get_output_by_device_name(
    adapter_luid: LUID,
    device_name: &str,
) -> anyhow::Result<(IDXGIOutput, u32, u32)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            if let Ok(desc) = adapter.GetDesc1()
                && desc.AdapterLuid.LowPart == adapter_luid.LowPart
                && desc.AdapterLuid.HighPart == adapter_luid.HighPart
            {
                let mut out_idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(out_idx) {
                    if let Ok(odesc) = output.GetDesc()
                        && decode_wide_z(&odesc.DeviceName).eq_ignore_ascii_case(device_name)
                    {
                        return Ok((output, adapter_idx, out_idx));
                    }
                    out_idx += 1;
                }
            }
            adapter_idx += 1;
        }
        anyhow::bail!("未在原显卡上找到显示器 {device_name}")
    }
}

use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

#[allow(dead_code)]
fn _check_desc_type(_d: DXGI_OUTPUT_DESC) {}

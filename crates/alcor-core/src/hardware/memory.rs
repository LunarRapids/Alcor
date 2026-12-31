//! Installed memory modules, from the SMBIOS tables (type 17, Memory Device).

use serde::{Deserialize, Serialize};
#[cfg(windows)]
use windows::Win32::System::SystemInformation::{
    FIRMWARE_TABLE_PROVIDER, GetPhysicallyInstalledSystemMemory, GetSystemFirmwareTable,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemoryInfo {
    /// Physically installed RAM in bytes (includes hardware-reserved memory).
    pub installed: u64,
    /// Configured speed in MT/s.
    pub speed: Option<u32>,
    pub slots_used: u32,
    pub slots_total: u32,
    /// e.g. `DIMM`, `SODIMM`; `onboard` for memory soldered to the board.
    pub form_factor: Option<String>,
    /// e.g. `DDR5`.
    pub kind: Option<String>,
    /// Firmware order, including empty devices. No serial or asset information.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<MemorySlot>,
}

/// Programmed controller timings, in DRAM clock cycles. Indices are physical
/// controller and channel numbers, independent of firmware slot ordering.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct MemoryTiming {
    pub controller: u8,
    pub channel: u8,
    pub cl: u16,
    pub rcd: u16,
    pub rcd_wr: Option<u16>,
    pub rp: u16,
    pub ras: u16,
    pub cwl: Option<u16>,
    pub rc: Option<u16>,
    pub rfc: Option<u16>,
    pub refi: Option<u32>,
    pub faw: Option<u16>,
    pub rrd_s: Option<u16>,
    pub rrd_l: Option<u16>,
}

impl MemoryTiming {
    /// Timing names and clock counts shared by the details page and a report.
    pub fn entries(&self, kind: Option<&str>) -> Vec<(&'static str, u32)> {
        let lp = matches!(kind, Some("LPDDR3" | "LPDDR4" | "LPDDR5"));
        let mut row = vec![("tCL", self.cl.into())];
        if let Some(wr) = self.rcd_wr {
            row.extend([("tRCDRD", self.rcd.into()), ("tRCDWR", wr.into())]);
        } else {
            row.push(("tRCD", self.rcd.into()));
        }
        row.extend([
            (if lp { "tRPpb" } else { "tRP" }, self.rp.into()),
            ("tRAS", self.ras.into()),
        ]);
        for (name, v) in [
            ("tCWL", self.cwl),
            ("tRC", self.rc),
            ("tRFC", self.rfc),
            ("tFAW", self.faw),
            ("tRRD_S", self.rrd_s),
            (
                if kind == Some("LPDDR3") {
                    "tRRD"
                } else {
                    "tRRD_L"
                },
                self.rrd_l,
            ),
        ] {
            if let Some(v) = v {
                row.push((name, v.into()))
            }
        }
        if let Some(v) = self.refi {
            row.push(("tREFI", v))
        }
        row
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTemperature {
    pub address: u8,
    pub celsius: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemorySensors {
    pub timings: Vec<MemoryTiming>,
    pub temperatures: Vec<MemoryTemperature>,
    pub timing_state: super::SensorState,
    pub temperature_state: super::SensorState,
}

impl MemorySensors {
    /// The hottest module's temperature, °C; none without a sensor read.
    pub fn hottest_celsius(&self) -> Option<f32> {
        self.temperatures
            .iter()
            .map(|sensor| sensor.celsius)
            .filter(|celsius| celsius.is_finite())
            .reduce(f32::max)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemorySlot {
    pub locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bank_locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_number: Option<String>,
    /// DRAM die vendor decoded from SPD (e.g. "SK Hynix", "Samsung", "Micron"), only when readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dram_manufacturer: Option<String>,
    /// XMP / EXPO overclock profile flag decoded from SPD (e.g. "XMP 3.0", "EXPO"), only when readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp_expo: Option<String>,
    pub populated: bool,
    pub capacity: Option<u64>,
    pub speed: Option<u32>,
    pub configured_speed: Option<u32>,
    pub ranks: Option<u8>,
    pub data_width: Option<u16>,
    pub total_width: Option<u16>,
    pub configured_mv: Option<u16>,
}

impl MemoryInfo {
    /// Infers the active memory channel count (e.g. 1 = Single, 2 = Dual, 4 = Quad) when
    /// SMBIOS bank/channel locators clearly distinguish channels; returns `None` if ambiguous.
    pub fn inferred_channels(&self) -> Option<u32> {
        let populated: Vec<&MemorySlot> = self.slots.iter().filter(|s| s.populated).collect();
        if populated.is_empty() {
            return None;
        }
        let mut channels = std::collections::HashSet::<String>::new();
        for slot in &populated {
            let ch = slot
                .bank_locator
                .as_deref()
                .and_then(extract_channel_token)
                .or_else(|| slot.locator.as_deref().and_then(extract_channel_token));
            if let Some(ch) = ch {
                channels.insert(ch);
            }
        }
        if !channels.is_empty() {
            return Some(channels.len() as u32);
        }
        // If total_slots >= 2 and only 1 populated, single channel is unambiguous.
        if populated.len() == 1 && self.slots_total >= 2 {
            return Some(1);
        }
        None
    }
}

fn extract_channel_token(text: &str) -> Option<String> {
    let upper = text.to_ascii_uppercase();
    for prefix in ["CHANNEL ", "CHANNEL_", "CHANNEL-", "CHANNEL", "CH ", "CH_", "CH-", "CH"] {
        if let Some(idx) = upper.find(prefix) {
            let rest = upper[idx + prefix.len()..].trim_start();
            let tok: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if !tok.is_empty() && tok.len() <= 2 {
                return Some(tok);
            }
        }
    }
    // Common desktop/laptop labels like "DIMM_A1", "DIMM B2", "P0 CHANNEL A".
    for word in upper.split(|c: char| !c.is_ascii_alphanumeric()) {
        if word.len() == 2
            && matches!(word.as_bytes()[0], b'A'..=b'H')
            && word.as_bytes()[1].is_ascii_digit()
        {
            return Some(word[..1].to_owned());
        }
    }
    None
}

/// Decodes a JEDEC JEP106 manufacturer ID (`(continuation_count, id_byte_with_or_without_parity)`).
pub fn decode_jedec_vendor(continuation: u8, id_raw: u8) -> Option<&'static str> {
    // Strip odd-parity bit 7 so both raw SPD/SMBIOS bytes (e.g. 0xAD, 0xCE) and 7-bit IDs match.
    let id = id_raw & 0x7F;
    match (continuation, id) {
        (0, 0x2C) => Some("Micron"),
        (0, 0x2D) => Some("SK Hynix"),         // 0xAD & 0x7F
        (0, 0x4E) => Some("Samsung"),          // 0xCE & 0x7F
        (0, 0x18) => Some("Kioxia / Toshiba"), // 0x98 & 0x7F
        (0, 0x1C) => Some("Eon"),
        (0, 0x3D) => Some("Tektronix"),
        (0, 0x7F) => None,
        (1, 0x18) => Some("Kingston"),         // 0x98 & 0x7F
        (2, 0x1A) => Some("Crucial"),
        (2, 0x1E) => Some("Corsair"),          // 0x9E & 0x7F
        (2, 0x7E) => Some("Elpida"),           // 0xFE & 0x7F
        (3, 0x0B) => Some("Nanya"),            // 0x0B (Bank 4)
        (3, 0x32) => Some("G.Skill"),
        (4, 0x4B) => Some("ADATA"),            // 0xCB & 0x7F
        (4, 0x30) => Some("OCZ"),              // 0xB0 & 0x7F
        (4, 0x4D) => Some("G.Skill"),          // 0xCD & 0x7F
        (4, 0x6F) => Some("TeamGroup"),        // 0xEF & 0x7F (Bank 5)
        (5, 0x02) => Some("Patriot"),
        (5, 0x51) => Some("Qimonda"),
        (5, 0x1B) => Some("Crucial"),          // 0x9B & 0x7F
        (6, 0x14) => Some("Mushkin"),          // 0x94 & 0x7F
        (7, 0x32) => Some("Winbond"),
        (8, 0x18) => Some("CXMT"),             // 0x98 & 0x7F
        _ => None,
    }
}

/// Normalizes a raw SMBIOS manufacturer string (often a 4-digit hex JEDEC code or vendor string).
fn normalize_manufacturer(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("hynix") || lower == "01ad" || lower == "80ad" || lower == "ad00000000000000" {
        return Some("SK Hynix".to_owned());
    }
    if lower.contains("samsung") || lower == "01ce" || lower == "80ce" || lower == "ce00000000000000" {
        return Some("Samsung".to_owned());
    }
    if lower.contains("micron") || lower == "012c" || lower == "802c" || lower == "2c00000000000000" {
        return Some("Micron".to_owned());
    }
    if lower.contains("kingston") || lower == "0198" || lower == "9801" {
        return Some("Kingston".to_owned());
    }
    if lower.contains("corsair") || lower == "029e" || lower == "02fe" {
        return Some("Corsair".to_owned());
    }
    if lower.contains("g.skill") || lower.contains("gskill") || lower == "04cd" {
        return Some("G.Skill".to_owned());
    }
    if lower.contains("crucial") {
        return Some("Crucial".to_owned());
    }
    if lower.contains("nanya") || lower == "030b" || lower == "830b" {
        return Some("Nanya".to_owned());
    }
    if lower.contains("cxmt") || lower.contains("changxin") || lower == "0918" || lower == "8918" {
        return Some("CXMT".to_owned());
    }
    if lower.contains("adata") || lower == "04cb" {
        return Some("ADATA".to_owned());
    }
    if lower.contains("team") {
        return Some("TeamGroup".to_owned());
    }
    if lower.contains("elpida") {
        return Some("Elpida".to_owned());
    }
    // Check 4-char hex JEDEC code like "80AD" or "0198".
    if trimmed.len() == 4 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        if let Ok(val) = u16::from_str_radix(trimmed, 16) {
            let bank = ((val >> 8) as u8) & 0x7F;
            let id = (val & 0xFF) as u8;
            if let Some(vendor) = decode_jedec_vendor(bank, id) {
                return Some(vendor.to_owned());
            }
            if bank > 0
                && let Some(vendor) = decode_jedec_vendor(bank - 1, id)
            {
                return Some(vendor.to_owned());
            }
        }
        return None;
    }
    // Reject all-hex/all-zero garbage strings like "0000", "FFFFFFFF".
    if trimmed.chars().all(|c| c == '0' || c == 'F' || c == 'f') {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(windows)]
const RSMB: FIRMWARE_TABLE_PROVIDER = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));

#[cfg(windows)]
pub fn memory_info() -> MemoryInfo {
    let mut info = MemoryInfo::default();
    let mut kb = 0u64;
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) }.is_ok() {
        info.installed = kb.saturating_mul(1024);
    }

    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    if size == 0 || size > 16 * 1024 * 1024 {
        return info;
    }
    let mut raw = Vec::new();
    if raw.try_reserve_exact(size as usize).is_err() {
        return info;
    }
    raw.resize(size as usize, 0);
    let read = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut raw)) } as usize;
    if !(8..=raw.len()).contains(&read) {
        return info;
    }
    parse_table(&raw[..read], &mut info);
    info
}

#[cfg(any(windows, test))]
fn parse_table(raw: &[u8], info: &mut MemoryInfo) {
    if raw.len() < 8 {
        return;
    }
    // RawSMBIOSData: 8-byte header, then the structure table.
    let table_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let table = &raw[8..][..table_len.min(raw.len() - 8)];

    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let kind = table[pos];
        let len = table[pos + 1] as usize;
        if len < 4 || pos + len > table.len() {
            break;
        }
        let formatted = &table[pos..pos + len];
        // Skip the string set, which ends with a double NUL.
        let mut end = pos + len;
        while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
            end += 1;
        }
        if kind == 17 && len >= 0x17 {
            read_memory_device(formatted, &table[pos + len..end], info);
        }
        if kind == 127 {
            break;
        }
        pos = end + 2;
    }
    // Older firmware may only have Speed. Do not mix maximum and configured rates.
    if info.speed.is_none() {
        info.speed = info.slots.iter().filter_map(|s| s.speed).min();
    }
}

#[cfg(any(windows, test))]
fn read_memory_device(d: &[u8], strings: &[u8], info: &mut MemoryInfo) {
    let u16_at = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| {
        d.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    let word = |o| u16_at(o).filter(|&x| x != 0 && x != u16::MAX);
    // SMBIOS 3.3+, Type 17. Extended speeds and size reserve bit 31.
    let rate = |base, extended| match u16_at(base)? {
        0 => None,
        u16::MAX => u32_at(extended).filter(|v| (1..=0x7fff_ffff).contains(v)),
        v => Some(u32::from(v)),
    };
    info.slots_total += 1;
    let size = u16_at(0x0C).unwrap_or(0);
    let smbios_str = |offset: usize| -> Option<String> {
        let idx = *d.get(offset)?;
        idx.checked_sub(1)
            .and_then(|index| strings.split(|&b| b == 0).nth(index as usize))
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && !s.chars().any(char::is_control)
                    && ![
                        "unknown",
                        "not specified",
                        "none",
                        "no dimm",
                        "empty",
                        "undefined",
                        "default string",
                        "to be filled by o.e.m.",
                        "manufacturer",
                        "partnum",
                        "part number",
                        "sernum",
                        "00000000",
                        "0000",
                    ]
                    .iter()
                    .any(|x| s.eq_ignore_ascii_case(x))
            })
            .map(str::to_owned)
    };
    let locator = smbios_str(0x10);
    let bank_locator = smbios_str(0x11);
    let raw_manufacturer = smbios_str(0x17).and_then(|m| normalize_manufacturer(&m));
    // SMBIOS 3.2+ Type 17 offset 0x2C: Module Manufacturer ID (JEP106 continuation + code).
    let jedec_module_vendor = u16_at(0x2C).and_then(|id| {
        let cont = (id & 0x7F) as u8;
        let code = ((id >> 8) & 0xFF) as u8;
        decode_jedec_vendor(cont, code).map(str::to_owned)
    });
    let manufacturer = raw_manufacturer.or(jedec_module_vendor);
    let part_number = smbios_str(0x1A).filter(|p| !p.chars().all(|c| c == '0' || c == '-'));
    let mut slot = MemorySlot {
        locator,
        bank_locator,
        manufacturer,
        part_number,
        populated: size != 0,
        ..Default::default()
    };
    if !slot.populated {
        info.slots.push(slot);
        return;
    }
    info.slots_used += 1;
    slot.capacity = match size {
        0xffff | 0x8000 => None,
        0x7fff => u32_at(0x1c)
            .filter(|v| (1..=0x7fff_ffff).contains(v))
            .map(|v| u64::from(v) << 20),
        v if v & 0x8000 != 0 => Some(u64::from(v & 0x7fff) << 10),
        v => Some(u64::from(v) << 20),
    };
    slot.data_width = word(0x0a);
    slot.total_width = word(0x08).filter(|&v| slot.data_width.is_none_or(|w| w <= v));
    slot.speed = rate(0x15, 0x54);
    slot.configured_speed = rate(0x20, 0x58);
    slot.ranks = d.get(0x1b).map(|v| v & 15).filter(|&v| v > 0);
    slot.configured_mv = word(0x26);
    if let Some(v) = slot.configured_speed {
        info.speed = Some(info.speed.map_or(v, |cur| cur.min(v)));
    }
    info.slots.push(slot);
    if info.form_factor.is_none() {
        info.form_factor = match d[0x0E] {
            0x09 => Some("DIMM".into()),
            0x0D => Some("SODIMM".into()),
            0x0F => Some("FB-DIMM".into()),
            // Soldered to the board; the UI names it.
            0x0B => Some("onboard".into()),
            _ => None,
        };
    }
    if info.kind.is_none() {
        info.kind = match d[0x12] {
            0x18 => Some("DDR3".into()),
            0x1A => Some("DDR4".into()),
            0x1B => Some("LPDDR".into()),
            0x1C => Some("LPDDR2".into()),
            0x1D => Some("LPDDR3".into()),
            0x1E => Some("LPDDR4".into()),
            0x22 => Some("DDR5".into()),
            0x23 => Some("LPDDR5".into()),
            _ => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_fields_are_independent_and_size_units_are_preserved() {
        let mut info = MemoryInfo::default();
        let mut d = [0u8; 92];
        d[16] = 2;
        d[8] = 72;
        d[10] = 64;
        d[27] = 0x82;
        d[12..14].copy_from_slice(&0x7fffu16.to_le_bytes());
        d[28..32].copy_from_slice(&49152u32.to_le_bytes());
        d[21..23].copy_from_slice(&5600u16.to_le_bytes());
        d[32..34].copy_from_slice(&4800u16.to_le_bytes());
        d[38..40].copy_from_slice(&1100u16.to_le_bytes());
        read_memory_device(&d, b"Bank\0DIMM 1", &mut info);
        let s = &info.slots[0];
        assert_eq!(s.locator.as_deref(), Some("DIMM 1"));
        assert_eq!(
            (s.capacity, s.speed, s.configured_speed),
            (Some(48 << 30), Some(5600), Some(4800))
        );
        assert_eq!(
            (s.ranks, s.data_width, s.total_width, s.configured_mv),
            (Some(2), Some(64), Some(72), Some(1100))
        );
        for (size, capacity) in [
            (0x8010u16, Some(16384)),
            (1024, Some(1 << 30)),
            (0xffff, None),
            (0x7fff, None),
            (0, None),
        ] {
            d[12..14].copy_from_slice(&size.to_le_bytes());
            read_memory_device(&d[..23], b"", &mut info);
            let s = info.slots.last().unwrap();
            assert_eq!(s.capacity, capacity);
            assert_eq!(s.configured_mv, None);
            assert_eq!(s.populated, size != 0);
        }
        assert_eq!((info.slots_used, info.slots_total), (5, 6));
    }

    #[test]
    fn extended_rates_and_truncated_table() {
        let mut raw = [0u8; 102];
        raw[4] = 94;
        raw[8] = 17;
        raw[9] = 92;
        let d = &mut raw[8..];
        d[12] = 8;
        d[21..23].fill(255);
        d[32..34].fill(255);
        d[84..88].copy_from_slice(&84000u32.to_le_bytes());
        d[88..92].copy_from_slice(&70000u32.to_le_bytes());
        let mut info = MemoryInfo::default();
        parse_table(&raw[..99], &mut info);
        assert!(info.slots.is_empty());
        parse_table(&raw, &mut info);
        assert_eq!(info.slots[0].speed, Some(84000));
        assert_eq!(info.speed, Some(70000));
    }

    #[test]
    fn jedec_vendor_decodes_parity_and_stripped_ids() {
        assert_eq!(decode_jedec_vendor(0, 0xAD), Some("SK Hynix"));
        assert_eq!(decode_jedec_vendor(0, 0x2D), Some("SK Hynix"));
        assert_eq!(decode_jedec_vendor(0, 0xCE), Some("Samsung"));
        assert_eq!(decode_jedec_vendor(0, 0x4E), Some("Samsung"));
        assert_eq!(decode_jedec_vendor(0, 0x2C), Some("Micron"));
        assert_eq!(decode_jedec_vendor(1, 0x98), Some("Kingston"));
        assert_eq!(decode_jedec_vendor(2, 0x9E), Some("Corsair"));
        assert_eq!(decode_jedec_vendor(3, 0x0B), Some("Nanya"));
        assert_eq!(decode_jedec_vendor(4, 0xCD), Some("G.Skill"));
        assert_eq!(decode_jedec_vendor(4, 0xEF), Some("TeamGroup"));
        assert_eq!(decode_jedec_vendor(5, 0x9B), Some("Crucial"));
        assert_eq!(decode_jedec_vendor(8, 0x98), Some("CXMT"));
    }
}

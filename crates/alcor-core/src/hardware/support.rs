//! Hardware whose readings Alcor does not decode yet. Each gap has a code
//! that names the hardware and nothing of its owner.

use super::{CpuInfo, CpuMetric, CpuSensors, Hardware, SensorState, SmuState};
use serde::{Deserialize, Serialize};

/// Why no reading of a whole processor is supported.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UnsupportedCpu {
    /// Neither Intel nor AMD.
    Vendor,
    Family,
    /// More than one processor: the readers address the first one only.
    Sockets,
}

/// Why a power table that the processor offers is not decoded.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UnsupportedSmuTable {
    /// No layout for this table version.
    Version,
    /// The version has a layout, confirmed on other processor models only.
    Processor,
}

/// How a request for frames of a table that is not decoded ended.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SmuSampleState {
    Sampled,
    /// Nothing is read of a table whose end is not known.
    SizeUnknown,
    /// The table is decoded, or this processor has none.
    NotNeeded,
    /// Another sample runs or has just been taken.
    Busy,
    /// The driver or the processor did not answer.
    #[default]
    Unavailable,
    ServiceUnavailable,
    ServiceOutdated,
}

impl SmuSampleState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sampled => "sampled",
            Self::SizeUnknown => "sizeUnknown",
            Self::NotNeeded => "notNeeded",
            Self::Busy => "busy",
            Self::Unavailable => "unavailable",
            Self::ServiceUnavailable => "serviceUnavailable",
            Self::ServiceOutdated => "serviceOutdated",
        }
    }
}

/// One reading of the whole table, with what the other sensors read then.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SmuTableFrame {
    /// Since the first frame was asked for.
    pub elapsed_ms: u32,
    /// Completion of the independent read relative to the table, signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_offset_ms: Option<i32>,
    /// Interval over which the package energy difference was measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_interval_ms: Option<u32>,
    /// The table as 32-bit words, most of them `f32` bits.
    pub words: Vec<u32>,
    /// From MSR and SMN, independent of the table.
    pub readings: CpuSensors,
    /// What unconfirmed offsets give. Never shown as a reading.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidate: Vec<CpuMetric>,
}

/// Frames of a table that is not decoded.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SmuTableSample {
    pub version: Option<u32>,
    pub state: SmuSampleState,
    /// The table's size; a frame holds its first page at most.
    pub bytes: u32,
    pub frames: Vec<SmuTableFrame>,
}

/// Hardware that Alcor finds but does not decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupportGap {
    Processor {
        reason: UnsupportedCpu,
        code: String,
    },
    SmuTable {
        reason: UnsupportedSmuTable,
        version: u32,
        code: String,
    },
    /// A Super I/O chip on the motherboard, by its ID.
    BoardChip { id: u16, code: String },
    /// The memory timings: this processor's controller is not read for this
    /// type of memory.
    Memory { kind: String, code: String },
}

impl SupportGap {
    pub fn code(&self) -> &str {
        match self {
            Self::Processor { code, .. }
            | Self::SmuTable { code, .. }
            | Self::BoardChip { code, .. }
            | Self::Memory { code, .. } => code,
        }
    }

    pub fn reportable(&self) -> bool {
        !matches!(self, Self::Processor { reason: UnsupportedCpu::Vendor, code }
            if code.starts_with("cpu:HygonGenuine:"))
    }

    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Processor { reason, .. } => match reason {
                UnsupportedCpu::Vendor => "vendor",
                UnsupportedCpu::Family => "family",
                UnsupportedCpu::Sockets => "sockets",
            },
            Self::SmuTable { reason, .. } => match reason {
                UnsupportedSmuTable::Version => "tableVersion",
                UnsupportedSmuTable::Processor => "processorModel",
            },
            Self::BoardChip { .. } => "chipId",
            Self::Memory { .. } => "memoryController",
        }
    }
}

fn vendor(cpu: &CpuInfo) -> String {
    let name: String = cpu
        .vendor
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(12)
        .collect();
    if name.is_empty() {
        "unknown".into()
    } else {
        name
    }
}

pub fn support_gaps(hardware: &Hardware) -> Vec<SupportGap> {
    let Some(sensors) = &hardware.cpu_sensors else {
        return Vec::new();
    };
    let mut found = gaps(&hardware.cpu, sensors, hardware.batteries.is_empty());
    if !found
        .iter()
        .any(|gap| matches!(gap, SupportGap::Processor { .. }))
    {
        found.extend(memory_gap(hardware));
    }
    found
}

fn memory_gap(hardware: &Hardware) -> Option<SupportGap> {
    const KINDS: [&str; 6] = ["DDR3", "DDR4", "DDR5", "LPDDR3", "LPDDR4", "LPDDR5"];
    let cpu = &hardware.cpu;
    let kind = hardware.memory.kind.as_deref()?;
    let unsupported = hardware.memory_sensors.as_deref()?.timing_state == SensorState::Unsupported;
    (unsupported && cpu.sockets == 1 && KINDS.contains(&kind)).then(|| SupportGap::Memory {
        kind: kind.to_owned(),
        code: format!(
            "memory:{}:{:02X}-{:02X}:{kind}",
            vendor(cpu),
            cpu.family,
            cpu.model
        ),
    })
}

fn gaps(cpu: &CpuInfo, sensors: &CpuSensors, board: bool) -> Vec<SupportGap> {
    let mut found = Vec::new();
    if sensors.state == SensorState::Unsupported
        && let Some(reason) = sensors.unsupported_cpu
    {
        let mut code = format!("cpu:{}:{:02X}-{:02X}", vendor(cpu), cpu.family, cpu.model);
        if reason == UnsupportedCpu::Sockets {
            code.push_str(&format!(":{}S", cpu.sockets));
        }
        found.push(SupportGap::Processor { reason, code });
    }
    if sensors.smu_state == Some(SmuState::UnsupportedTable)
        && let Some(version) = sensors.smu_table_version
    {
        let reason = sensors
            .unsupported_smu_table
            .unwrap_or(UnsupportedSmuTable::Version);
        let mut code = format!("amd-smu:{version:08X}");
        if reason == UnsupportedSmuTable::Processor {
            code.push_str(&format!(":{:02X}-{:02X}", cpu.family, cpu.model));
        }
        found.push(SupportGap::SmuTable {
            reason,
            version,
            code,
        });
    }
    if board && let Some(id) = sensors.unknown_board_chip {
        found.push(SupportGap::BoardChip {
            id,
            code: format!("superio:{id:04X}"),
        });
    }
    found
}

/// Writes each gap to the log once per start.
#[derive(Default)]
pub struct SupportLog {
    written: std::collections::BTreeSet<String>,
}

impl SupportLog {
    pub fn note(&mut self, hardware: &Hardware) {
        for gap in support_gaps(hardware) {
            if self.admit(gap.code()) {
                log::info!(
                    target: "alcor_diagnostics",
                    "hardware support; item={}; reason={}; cpu={} {:02X}h/{:02X}h/{:X}",
                    gap.code(),
                    gap.reason(),
                    vendor(&hardware.cpu),
                    hardware.cpu.family,
                    hardware.cpu.model,
                    hardware.cpu.stepping,
                );
            }
        }
    }

    fn admit(&mut self, code: &str) -> bool {
        self.written.len() < 16 && self.written.insert(code.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MemoryInfo, MemorySensors};
    use super::*;

    fn cpu(vendor: &str, family: u32, model: u32, sockets: u32) -> CpuInfo {
        CpuInfo {
            vendor: vendor.into(),
            family,
            model,
            sockets,
            ..Default::default()
        }
    }

    fn codes(cpu: &CpuInfo, sensors: &CpuSensors) -> Vec<String> {
        gaps(cpu, sensors, true)
            .iter()
            .map(|gap| gap.code().to_owned())
            .collect()
    }

    #[test]
    fn a_table_is_named_by_version_and_by_processor_where_that_is_the_reason() {
        let phoenix = cpu("AuthenticAMD", 0x19, 0x74, 1);
        let mut sensors = CpuSensors {
            state: SensorState::Ready,
            smu_state: Some(SmuState::UnsupportedTable),
            smu_table_version: Some(0x4c0007),
            unsupported_smu_table: Some(UnsupportedSmuTable::Version),
            ..Default::default()
        };
        assert_eq!(codes(&phoenix, &sensors), ["amd-smu:004C0007"]);
        sensors.unsupported_smu_table = Some(UnsupportedSmuTable::Processor);
        assert_eq!(codes(&phoenix, &sensors), ["amd-smu:004C0007:19-74"]);
        sensors.unsupported_smu_table = None;
        assert_eq!(codes(&phoenix, &sensors), ["amd-smu:004C0007"]);
        for state in [SmuState::Pending, SmuState::Unavailable, SmuState::Ready] {
            sensors.smu_state = Some(state);
            assert!(codes(&phoenix, &sensors).is_empty());
        }
    }

    #[test]
    fn an_unsupported_processor_says_why_and_only_when_the_service_does() {
        let mut sensors = CpuSensors::unavailable(SensorState::Unsupported);
        let server = cpu("GenuineIntel", 6, 0x3f, 2);
        assert!(codes(&server, &sensors).is_empty());
        sensors.unsupported_cpu = Some(UnsupportedCpu::Sockets);
        assert_eq!(codes(&server, &sensors), ["cpu:GenuineIntel:06-3F:2S"]);
        sensors.unsupported_cpu = Some(UnsupportedCpu::Vendor);
        assert_eq!(
            codes(&cpu("HygonGenuine", 0x18, 1, 1), &sensors),
            ["cpu:HygonGenuine:18-01"]
        );
        for (vendor, reportable) in [("HygonGenuine", false), ("CentaurHauls", true)] {
            let found = gaps(&cpu(vendor, 7, 0x3b, 1), &sensors, true);
            assert_eq!(found[0].reportable(), reportable, "{vendor}");
        }
    }

    #[test]
    fn memory_is_named_by_its_controller_and_type() {
        let hardware = Hardware {
            cpu: std::sync::Arc::new(cpu("GenuineIntel", 6, 0x55, 1)),
            cpu_sensors: Some(CpuSensors {
                state: SensorState::Ready,
                ..Default::default()
            }),
            memory_sensors: Some(std::sync::Arc::new(MemorySensors {
                timing_state: SensorState::Unsupported,
                ..Default::default()
            })),
            memory: std::sync::Arc::new(MemoryInfo {
                kind: Some("DDR4".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let codes: Vec<_> = support_gaps(&hardware)
            .iter()
            .map(|gap| gap.code().to_owned())
            .collect();
        assert_eq!(codes, ["memory:GenuineIntel:06-55:DDR4"]);
    }
}

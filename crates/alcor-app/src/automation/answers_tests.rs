use std::sync::Arc;

use alcor_core::hardware::{BatteryInfo, BatteryStats, GpuInfo, GpuStats, NicInfo, NicStats};
use alcor_core::process::ProcessRow;
use alcor_core::services::ServiceInfo;
use alcor_core::sessions::LogonSession;
use alcor_core::startup::StartupItem;
use alcor_core::{ProcessBirthMs, Snapshot};
use serde_json::Value;

use super::*;

const NOW: i64 = 1_796_365_925_000;
const HOME: &str = r"C:\Users\Contoso";

struct Fake {
    snapshot: Option<Arc<Snapshot>>,
    services: Result<Vec<ServiceInfo>, String>,
    startup: Vec<StartupItem>,
    folders: Vec<(String, &'static str)>,
}

impl Sources for Fake {
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.snapshot.clone()
    }

    fn services(&self) -> Result<Vec<ServiceInfo>, String> {
        self.services.clone()
    }

    fn startup(&self) -> Vec<StartupItem> {
        self.startup.clone()
    }

    fn now(&self) -> i64 {
        NOW
    }

    fn offset_at(&self, _: i64) -> i32 {
        8 * 3600
    }

    fn folders(&self) -> &[(String, &'static str)] {
        &self.folders
    }

    fn gaming_telemetry(&self) -> Value {
        json!({ "fps": 144.0, "low1Fps": 112.0, "source": "etw" })
    }

    fn system_specs(&self) -> Value {
        json!({ "boardProduct": "Contoso Z790", "osName": "Windows 11" })
    }

    fn recording_status(&self) -> Value {
        json!({ "recording": false, "replay": true, "encoder": "NVENC AV1" })
    }
}

fn row(pid: u32, ppid: u32, name: &str, cpu: f32, memory_mib: u64) -> ProcessRow {
    ProcessRow {
        pid,
        ppid,
        name: name.into(),
        create_time: ProcessBirthMs(NOW - 60_000 + i64::from(pid)),
        cpu,
        private_ws: memory_mib << 20,
        ..Default::default()
    }
}

fn machine() -> Fake {
    let mut snapshot = Snapshot {
        timestamp: NOW - 500,
        ..Default::default()
    };
    let mut browser = row(100, 4, "browser.exe", 30., 900);
    browser.path = Some(format!(r"{HOME}\AppData\Local\Browser\browser.exe").into());
    browser.description = Some("Contoso Browser".into());
    snapshot.processes = vec![
        row(4, 0, "System", 1., 1),
        browser,
        row(101, 100, "browser.exe", 10., 300),
        row(102, 100, "browser.exe", 5., 200),
        row(200, 4, "editor.exe", 20., 2000),
    ];
    let mut nic = NicInfo::default();
    nic.name = "Ethernet".into();
    nic.mac = Some("02-00-5E-10-00-01".into());
    nic.ipv4 = vec!["192.0.2.10".into()];
    nic.ipv6 = vec!["2001:db8::10".into()];
    snapshot.hardware.nics = vec![NicStats {
        info: Arc::new(nic),
        rx: 2048,
        tx: 1024,
        wifi: None,
    }];
    let mut gpu_info = GpuInfo::default();
    gpu_info.name = "Contoso RTX 4060".into();
    gpu_info.dedicated_total = 8 << 30;
    snapshot.hardware.gpus = vec![GpuStats {
        info: Arc::new(gpu_info),
        util: 42.5,
        dedicated_used: 2 << 30,
        temperature: Some(61.0),
        board_power: Some(85.0),
        clock_mhz: Some(2100.0),
        ..Default::default()
    }];
    snapshot.hardware.batteries = vec![BatteryStats {
        info: Arc::new(BatteryInfo {
            serial: "SECRET-SERIAL-999".into(),
            designed_capacity: Some(80_000),
            full_capacity: Some(74_000),
            cycle_count: Some(120),
            ..Default::default()
        }),
        percent: 78.0,
        rate: Some(-16_400),
        state: "discharging",
        plugged_in: false,
        remaining: Some(15_600),
        ..Default::default()
    }];
    snapshot.sessions = vec![LogonSession {
        id: 1,
        user: "alice".into(),
        domain: "CONTOSO-PC".into(),
        ..Default::default()
    }];
    let services = vec![
        ServiceInfo {
            name: "Dnscache".into(),
            display_name: "DNS Client".into(),
            state: "running",
            start_type: Some("auto"),
            pid: 1200,
            path: Some(r"C:\Windows\system32\svchost.exe -k NetworkService -p".into()),
            account: Some(r"NT AUTHORITY\NetworkService".into()),
            shared: true,
            ..Default::default()
        },
        ServiceInfo {
            name: "ContosoUpdate".into(),
            display_name: "Contoso Updater".into(),
            state: "stopped",
            start_type: Some("manual"),
            path: Some(format!(r"{HOME}\updater.exe --token secret").into()),
            account: Some(r"CONTOSO-PC\alice".into()),
            ..Default::default()
        },
    ];
    let startup = vec![StartupItem {
        id: "run|Tool".into(),
        name: "Contoso Tool".into(),
        publisher: Some("Contoso".into()),
        command: format!(r#""{HOME}\tool.exe" --secret-flag"#),
        path: Some(format!(r"{HOME}\tool.exe")),
        location: "registry",
        enabled: true,
        machine: false,
        exists: true,
        ..Default::default()
    }];
    Fake {
        snapshot: Some(Arc::new(snapshot)),
        services: Ok(services),
        startup,
        folders: vec![
            (format!(r"{HOME}\AppData\Local"), "LOCALAPPDATA"),
            (HOME.into(), "USERPROFILE"),
        ],
    }
}

#[test]
fn answers_never_leak_private_fields() {
    let fake = machine();
    let outputs = [
        answer(&Query::Overview, &fake).unwrap(),
        answer(&Query::HardwareTelemetry, &fake).unwrap(),
        answer(&Query::SystemSpecs, &fake).unwrap(),
        answer(&Query::RecordingStatus, &fake).unwrap(),
        answer(
            &Query::Processes {
                sort: ProcessSort::Cpu,
                limit: 10,
                name: None,
                by_name: false,
            },
            &fake,
        )
        .unwrap(),
        answer(&Query::Process { pid: 100 }, &fake).unwrap(),
        answer(
            &Query::Services {
                state: None,
                name: None,
                limit: 50,
            },
            &fake,
        )
        .unwrap(),
        answer(&Query::Startup, &fake).unwrap(),
    ];
    let text = outputs
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in [
        "alice",
        "CONTOSO-PC",
        "192.0.2.10",
        "2001:db8::10",
        "02-00-5E-10-00-01",
        "SECRET-SERIAL-999",
        "--secret-flag",
        "--token",
        HOME,
    ] {
        assert!(!text.contains(forbidden), "leaked {forbidden}");
    }
    assert!(text.contains("%LOCALAPPDATA%"));
    assert!(text.contains("%USERPROFILE%"));
}

#[test]
fn overview_and_alcor_tools_return_live_telemetry_and_no_history() {
    let fake = machine();
    let ov = answer(&Query::Overview, &fake).unwrap();
    assert!(ov.get("history").is_none());
    assert_eq!(ov["batteries"][0]["watts"], -16.4);
    assert_eq!(ov["batteries"][0]["healthPercent"], 92.5);
    assert_eq!(ov["gpus"][0]["index"], 0);

    let hw = answer(&Query::HardwareTelemetry, &fake).unwrap();
    assert_eq!(hw["gaming"]["fps"], 144.0);
    assert_eq!(hw["gpus"][0]["name"], "Contoso RTX 4060");

    let specs = answer(&Query::SystemSpecs, &fake).unwrap();
    assert_eq!(specs["inventory"]["boardProduct"], "Contoso Z790");

    let rec = answer(&Query::RecordingStatus, &fake).unwrap();
    assert_eq!(rec["encoder"], "NVENC AV1");
}

#[test]
fn processes_sort_group_and_filter() {
    let fake = machine();
    let grouped = answer(
        &Query::Processes {
            sort: ProcessSort::Cpu,
            limit: 10,
            name: None,
            by_name: true,
        },
        &fake,
    )
    .unwrap();
    assert_eq!(grouped["programs"][0]["name"], "browser.exe");
    assert_eq!(grouped["programs"][0]["processes"], 3);
    assert_eq!(grouped["programs"][0]["cpuPercent"], 45.0);
}

#[test]
fn process_groups_and_child_names_use_the_same_case_mapping_as_search() {
    let mut fake = machine();
    let snapshot = Arc::get_mut(fake.snapshot.as_mut().unwrap()).unwrap();
    let base = snapshot.processes[0].clone();
    let make = |pid: u32, ppid: u32, name: &str, cpu: f32, mem_mb: u64| {
        let mut p = base.clone();
        p.pid = pid;
        p.ppid = ppid;
        p.name = name.into();
        p.cpu = cpu;
        p.private_ws = mem_mb << 20;
        p.counters_pending = false;
        p
    };
    snapshot.processes = vec![
        make(4, 0, "System", 1., 1),
        make(10, 4, "Éditeur.exe", 7., 20),
        make(11, 4, "éditeur.EXE", 3., 30),
        make(12, 4, "Editeur.exe", 5., 10),
    ];
    let result = answer(
        &Query::Processes {
            sort: ProcessSort::Cpu,
            limit: 1,
            name: Some("ÉDITEUR".into()),
            by_name: true,
        },
        &fake,
    )
    .unwrap();
    assert_eq!(result["matched"], 2);
    assert_eq!(result["groups"], 1);
    assert_eq!(result["programs"][0]["name"], "Éditeur.exe");
    assert_eq!(result["programs"][0]["cpuPercent"], 10.);
    let parent = answer(&Query::Process { pid: 4 }, &fake).unwrap();
    assert_eq!(parent["children"]["count"], 3);
    assert_eq!(parent["children"]["names"].as_array().unwrap().len(), 2);
}

#[test]
fn pending_processes_contribute_identity_but_no_counter_readings() {
    let mut fake = machine();
    let snapshot = Arc::get_mut(fake.snapshot.as_mut().unwrap()).unwrap();
    let base = snapshot.processes[0].clone();
    let make = |pid: u32, name: &str, cpu: f32, mem_mb: u64, pending: bool| {
        let mut p = base.clone();
        p.pid = pid;
        p.ppid = 4;
        p.name = name.into();
        p.cpu = cpu;
        p.private_ws = mem_mb << 20;
        p.counters_pending = pending;
        p.gpu = if pending { 50. } else { 5. };
        p.gpu_dedicated = Some(if pending { 700 << 20 } else { 30 << 20 });
        p.gpu_shared = None;
        p
    };
    let pending = make(10, "new.exe", 90., 900, true);
    let sibling = make(11, "mixed.exe", 50., 500, true);
    let measured = make(12, "mixed.exe", 0., 20, false);
    snapshot.processes = vec![pending, sibling, measured];

    let details = answer(&Query::Process { pid: 10 }, &fake).unwrap();
    assert_eq!(details["pid"], 10);
    for key in [
        "session",
        "windowsComponent",
        "suspended",
        "efficiencyMode",
        "basePriority",
        "cpuPercent",
        "cpuTimeSeconds",
        "privateMemoryMiB",
        "workingSetMiB",
        "commitMiB",
        "ioReadKiBps",
        "ioWriteKiBps",
        "gpuPercent",
        "gpuDedicatedMiB",
        "gpuSharedMiB",
        "threads",
        "handles",
    ] {
        assert_eq!(details.get(key), Some(&Value::Null), "{key}");
        let told = answer(&Query::Process { pid: 12 }, &fake).unwrap();
        assert_eq!(told[key].is_null(), key == "gpuSharedMiB", "{key}");
    }
    let list = answer(
        &Query::Processes {
            sort: ProcessSort::Cpu,
            limit: 3,
            name: None,
            by_name: false,
        },
        &fake,
    )
    .unwrap();
    let groups = answer(
        &Query::Processes {
            sort: ProcessSort::Memory,
            limit: 2,
            name: None,
            by_name: true,
        },
        &fake,
    )
    .unwrap();
    let mixed = &groups["programs"][0];
    assert_eq!(mixed["processes"], 2);
    assert_eq!(mixed["cpuPercent"], 0.);
    assert_eq!(mixed["memoryMiB"], 20.);
    assert_eq!(mixed["gpuPercent"], 5.);
    assert_eq!(mixed["gpuMemoryMiB"], 30.);
    for key in ["cpuPercent", "memoryMiB", "gpuPercent", "gpuMemoryMiB"] {
        let unmeasured = Some(&Value::Null);
        assert_eq!(list["processes"][1].get(key), unmeasured, "{key}");
        assert_eq!(groups["programs"][1].get(key), unmeasured, "{key}");
    }
}

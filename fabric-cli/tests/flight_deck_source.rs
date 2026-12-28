#![forbid(unsafe_code)]
//! The live source against a made-up host and real collector files.

use fabric_cli::flight_deck::source::{
    LiveSource, SourcePaths, parse_heartbeat, parse_nvidia_smi_line,
};
use fabric_core::flight_deck::{
    BindObservation, LiveStateStatus, TelemetrySourcePort, project_flight_deck,
};
use fabric_core::{HostSnapshot, ProcessSample, SelfHealthSummary, SliceSummary};
use fabric_store::{PersistedLiveState, now_unix_ms};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

struct Host(PathBuf);

impl Host {
    fn new(tag: &str) -> Self {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| "/data/tmp".into());
        let root = PathBuf::from(base).join(format!("fabric-deck-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn paths(&self) -> SourcePaths {
        SourcePaths {
            data_dir: self.0.join("collector"),
            sys: self.0.join("sys"),
            proc: self.0.join("proc"),
            nvidia_smi: Some(self.0.join("nvidia-smi")),
        }
    }

    fn live_state(&self, at: i64, written: u64) {
        let state = PersistedLiveState {
            schema_version: "fabric.live_state.v1".into(),
            updated_at_unix_ms: at,
            snapshot: HostSnapshot {
                timestamp_unix_ms: at,
                slices: vec![SliceSummary {
                    slice_name: "fabrico11y.slice".into(),
                    io_write_bytes: written,
                    ..SliceSummary::default()
                }],
                processes: vec![ProcessSample {
                    comm: "acumen-cli".into(),
                    ..ProcessSample::default()
                }],
                self_health: SelfHealthSummary {
                    rss_bytes: 40 * 1024 * 1024,
                    ..SelfHealthSummary::default()
                },
                ..HostSnapshot::default()
            },
            drift: Default::default(),
            graph: Default::default(),
        };
        self.write(
            "collector/state/live_state.json",
            serde_json::to_vec(&state).unwrap(),
        );
    }

    fn hardware(&self, nvidia_smi_line: &str) {
        self.write(
            "nvidia-smi",
            format!("#!/bin/sh\nprintf '%s\\n' '{nvidia_smi_line}'\nexec sleep 60\n"),
        );
        fs::set_permissions(self.0.join("nvidia-smi"), fs::Permissions::from_mode(0o755)).unwrap();
        let pci = "sys/bus/pci/devices/0000:01:00.0";
        self.write(&format!("{pci}/vendor"), "0x10de\n");
        self.write(&format!("{pci}/class"), "0x030000\n");
        self.write(&format!("{pci}/power/runtime_status"), "active\n");
        self.write(
            &format!("{pci}/resource"),
            "0x00000000fb000000 0x00000000fbffffff 0x0000000000040200\n\
             0x0000000800000000 0x00000008ffffffff 0x000000000014220c\n",
        );
        self.write("sys/class/powercap/intel-rapl:0/energy_uj", "1000000\n");
        let cpu = "sys/devices/system/cpu/cpu0/cpufreq";
        self.write(
            &format!("{cpu}/energy_performance_preference"),
            "performance\n",
        );
        self.write(&format!("{cpu}/scaling_driver"), "amd-pstate-epp\n");
        self.write(&format!("{cpu}/scaling_cur_freq"), "3200000\n");
        self.write("sys/class/hwmon/hwmon2/name", "k10temp\n");
        self.write("sys/class/hwmon/hwmon2/temp1_input", "61250\n");
        self.write("sys/block/nvme0n1/device/model", "BC711 NVMe SK hynix\n");
        self.write("sys/block/zram0/mm_stat", "0\n");
        let net = "sys/class/net/enp3s0";
        self.write(&format!("{net}/device/vendor"), "0x10ec\n");
        self.write(&format!("{net}/operstate"), "up\n");
        self.write(&format!("{net}/speed"), "2500\n");
        self.write(
            "proc/net/tcp",
            "  sl  local_address rem_address   st\n\
             \x20  0: 0100007F:1F90 00000000:0000 0A 0 0\n\
             \x20  1: 0100007F:4420 00000000:0000 0A 0 0\n",
        );
        self.counters(0);
    }

    fn counters(&self, step: u64) {
        self.write(
            "sys/class/powercap/intel-rapl:0/energy_uj",
            format!("{}\n", 1_000_000 + step * 1_000_000),
        );
        self.write(
            "proc/diskstats",
            format!(
                " 259 0 nvme0n1 10 0 800 5 20 0 {} 5 0 0 0\n 259 1 nvme0n1p1 1 0 8 1 9 0 999999 1 0 0 0\n",
                1_600 + step * 2_048
            ),
        );
        self.write(
            "proc/stat",
            format!(
                "cpu  {0} 0 0 {1} 0 0 0 0\ncpu0 {0} 0 0 {1} 0 0 0 0\n",
                100 + step * 25,
                900 + step * 75
            ),
        );
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SERVING: &str = "NVIDIA GeForce RTX 3050 Ti Laptop GPU, 1350, 5501, 71, 58, 21.04, 2800, 4096, 3, 8, 0x0000000000000002";

#[test]
fn a_serving_host_is_read_from_its_own_files() {
    let host = Host::new("serving");
    host.hardware(SERVING);
    let now = now_unix_ms();
    host.write("collector/heartbeat.epoch", format!("{}\n", now / 1_000));
    host.live_state(now - 2_000, 1_000_000);
    host.write("collector/olap/metrics/a.parquet", vec![0_u8; 1_500]);

    let mut source = LiveSource::new(&host.paths());
    let first = source.sample();
    assert_eq!(first.cpu.rapl_mw, None, "one reading has no rate");
    assert_eq!(first.disks[0].write_bytes_per_s, None);
    std::thread::sleep(Duration::from_millis(200));
    host.counters(1);
    host.live_state(now, 3_000_000);
    let sample = source.sample();

    let gpu = sample.gpu.as_ref().expect("nvidia-smi answered");
    assert_eq!(gpu.power_mw, Some(21_040));
    assert_eq!(gpu.vram_used_mib, Some(2_800));
    assert_eq!(gpu.bar1_mib, Some(4_096));
    assert!(
        sample
            .cpu
            .rapl_mw
            .is_some_and(|mw| (1_000..=5_000).contains(&mw))
    );
    assert_eq!(sample.cpu.util_bps, Some(2_500));
    assert_eq!(sample.cpu.temp_c, Some(61));
    assert_eq!(sample.cpu.cores[0].freq_mhz, Some(3_200));
    assert_eq!(sample.cpu.epp.as_deref(), Some("performance"));
    assert_eq!(sample.disks.len(), 1, "zram and partitions are not disks");
    let written = sample.disks[0].write_bytes_per_s.unwrap();
    assert!((1_048_576..=5_242_880).contains(&written), "{written}");
    assert_eq!(sample.network.links[0].speed_mbps, Some(2_500));
    assert_eq!(sample.network.bind, BindObservation::Loopback);
    assert_eq!(sample.network.tunnel_up, Some(true));
    assert_eq!(sample.collector.heartbeat_unix_s, Some(now / 1_000));
    assert_eq!(sample.collector.write_bytes_per_s, Some(1_000_000));
    assert_eq!(sample.collector.olap_bytes, Some(1_500));
    assert!(sample.collector.acumen_running);
    assert!(sample.energy.gpu_uj > 0 && sample.energy.cpu_uj > 0);

    let view = project_flight_deck(&sample);
    assert_eq!(view.top.state.label(), "SERVING");
    assert!(!view.top.demo);
}

#[test]
fn broken_and_missing_files_stay_broken_and_missing() {
    let host = Host::new("broken");
    fs::create_dir_all(host.0.join("collector")).unwrap();
    let mut source = LiveSource::new(&host.paths());
    let sample = source.sample();
    assert_eq!(sample.collector.live_state, LiveStateStatus::Missing);
    assert_eq!(sample.collector.heartbeat_unix_s, None);
    assert!(sample.gpu.is_none() && sample.gpu_unavailable.is_some());
    let view = project_flight_deck(&sample);
    assert_eq!(view.top.state.label(), "STATE UNKNOWN");
    assert_eq!(view.sections[4].health.badge(), "CRIT");

    // A good file, then the same file cut short: nothing may linger.
    let now = now_unix_ms();
    host.live_state(now, 1);
    assert!(source.sample().collector.rss_bytes.is_some());
    let path = host.0.join("collector/state/live_state.json");
    let whole = fs::read(&path).unwrap();
    fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    host.write("collector/heartbeat.epoch", (now / 1_000 - 181).to_string());
    let sample = source.sample();
    assert_eq!(
        sample.collector.live_state,
        LiveStateStatus::Unreadable("the file is cut short".into())
    );
    assert_eq!(sample.collector.rss_bytes, None);
    assert_eq!(
        project_flight_deck(&sample).sections[4].health.badge(),
        "CRIT"
    );

    // A symlink is refused rather than followed.
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(host.0.join("collector/heartbeat.epoch"), &path).unwrap();
    assert!(matches!(
        source.sample().collector.live_state,
        LiveStateStatus::Unreadable(_)
    ));
}

#[test]
fn a_sleeping_gpu_is_not_woken() {
    let host = Host::new("asleep");
    host.hardware(SERVING);
    host.write(
        "nvidia-smi",
        format!("#!/bin/sh\n: > '{}/woken'\n", host.0.display()),
    );
    host.write(
        "sys/bus/pci/devices/0000:01:00.0/power/runtime_status",
        "suspended\n",
    );
    let sample = LiveSource::new(&host.paths()).sample();
    assert!(sample.gpu.as_ref().is_some_and(|gpu| gpu.asleep));
    assert!(!host.0.join("woken").exists());
    assert_eq!(
        project_flight_deck(&sample).top.state.label(),
        "IDLE PARKED"
    );
}

/// Path, size, contents and modification time of everything under a directory.
fn tree(root: &Path) -> BTreeMap<PathBuf, (u64, SystemTime, Vec<u8>)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let bytes = if meta.is_dir() {
            pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            Vec::new()
        } else {
            fs::read(&path).unwrap()
        };
        found.insert(path, (meta.len(), meta.modified().unwrap(), bytes));
    }
    found
}

#[test]
fn the_command_reads_the_data_dir_and_writes_nothing_to_it() {
    let host = Host::new("readonly");
    let now = now_unix_ms();
    host.live_state(now, 1);
    host.write("collector/heartbeat.epoch", (now / 1_000).to_string());
    host.write("collector/state/catalog.redb", "not a catalog");
    let data_dir = host.0.join("collector");
    let before = tree(&data_dir);
    let out = Command::new(env!("CARGO_BIN_EXE_fabric"))
        .args(["--data-dir", data_dir.to_str().unwrap()])
        .args(["flight-deck", "--cols", "120", "--rows", "40"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert_eq!(before, tree(&data_dir));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("40.0 MiB"), "live_state.json was not used");
    for phantom in ["DEMO MODE", "sp2", "sp3", "tr-7b11c0de", "3484/4096"] {
        assert!(!text.contains(phantom), "{phantom}");
    }
}

#[test]
fn the_fault_matrix_leaves_the_data_dir_alone() {
    let host = Host::new("matrix");
    host.write("collector/state/live_state.json", "{}");
    let data_dir = host.0.join("collector");
    let before = tree(&data_dir);
    let out = Command::new(env!("CARGO_BIN_EXE_fabric"))
        .args(["--data-dir", data_dir.to_str().unwrap()])
        .args(["tui", "--run-fault-matrix"])
        .arg(host.0.join("receipt/matrix.json"))
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(before, tree(&data_dir));
}

#[test]
fn unreadable_gpu_cells_stay_empty() {
    let gpu =
        parse_nvidia_smi_line("RTX, [N/A], 405, [Not Supported], 44, 9.00, 0, 4096, 1, 8, [N/A]\n")
            .unwrap();
    assert_eq!(gpu.sm_clock_mhz, None);
    assert_eq!(gpu.util_pct, None);
    assert_eq!(gpu.clock_event_bits, None);
    assert_eq!((gpu.power_mw, gpu.vram_used_mib), (Some(9_000), Some(0)));
    assert!(parse_nvidia_smi_line("Failed to initialize NVML: Unknown Error").is_none());
}

#[test]
fn heartbeats_may_be_seconds_or_milliseconds() {
    assert_eq!(parse_heartbeat("1798480000\n"), Some(1_798_480_000));
    assert_eq!(parse_heartbeat("1798480000123"), Some(1_798_480_000));
    assert_eq!(parse_heartbeat("soon"), None);
    assert_eq!(parse_heartbeat("-5"), None);
}

#[test]
fn the_demo_exports_every_section_and_json_under_its_badge() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_fabric"))
            .args(["flight-deck", "--demo"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let deck = run(&["--cols", "160", "--rows", "45"]);
    assert_eq!(deck.lines().count(), 45, "the overview never scrolls");
    assert!(deck.contains("DEMO MODE"));
    for (index, title) in ["Silicon", "Memory", "Inference", "Custody", "Collector"]
        .into_iter()
        .enumerate()
    {
        assert!(deck.contains(title), "missing {title}");
        let detail = run(&["--section", &(index + 1).to_string()]);
        assert!(detail.contains(title) && detail.contains("esc back"));
    }
    let json: serde_json::Value = serde_json::from_str(&run(&["--format", "json"])).unwrap();
    assert_eq!(json["data"]["demo"], true);
    assert_eq!(
        json["data"]["view"]["sections"].as_array().unwrap().len(),
        5
    );
}

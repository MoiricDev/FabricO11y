//! The six appliance states the flight deck is judged on.

use fabric_core::flight_deck::{
    BindObservation, CollectorSample, CoreSample, CpuSample, DiskSample, FlightDeckSample,
    GpuSample, LinkKind, LinkSample, LiveStateStatus, MemorySample, NetworkSample, PsiSample,
    SignalSet, SignalValue, SpindleStatus, demo_flight_deck_sample,
};

pub const NOW_MS: i64 = 1_798_480_000_000;
const EPP_DRIFT: &str = "PCIe can sleep";
const MIB: u64 = 1024 * 1024;

pub struct State {
    pub name: &'static str,
    pub sample: FlightDeckSample,
    /// Badges of Silicon, Memory, Inference, Custody and Collector.
    pub badges: [&'static str; 5],
    /// Text that must be on the overview at every size.
    pub shows: &'static [&'static str],
    pub hides: &'static [&'static str],
}

fn gpu(clock: u32, milliwatts: u32, used_mib: u64) -> GpuSample {
    GpuSample {
        name: Some("NVIDIA GeForce RTX 3050 Ti Laptop GPU".into()),
        sm_clock_mhz: Some(clock),
        mem_clock_mhz: Some(5_501),
        util_pct: Some(if used_mib == 0 { 0 } else { 64 }),
        temp_c: Some(44),
        power_mw: Some(milliwatts),
        vram_used_mib: Some(used_mib),
        vram_total_mib: Some(4_096),
        pcie_gen: Some(3),
        pcie_width: Some(8),
        clock_event_bits: Some(1),
        bar1_mib: Some(4_096),
        ..GpuSample::default()
    }
}

fn idle(nvme_write: u64) -> FlightDeckSample {
    FlightDeckSample {
        now_unix_ms: NOW_MS,
        hostname: Some("g15-01".into()),
        gpu: Some(gpu(210, 9_000, 0)),
        cpu: CpuSample {
            rapl_mw: Some(4_200),
            driver: Some("amd-pstate-epp".into()),
            epp: Some("balance_performance".into()),
            util_bps: Some(130),
            temp_c: Some(41),
            cores: (0..16)
                .map(|id| CoreSample {
                    id,
                    util_bps: Some(id * 20),
                    freq_mhz: Some(1_400),
                })
                .collect(),
        },
        memory: MemorySample {
            total_bytes: Some(7_270 * MIB),
            available_bytes: Some(5_900 * MIB),
            swap_total_bytes: Some(3_635 * MIB),
            swap_used_bytes: Some(120 * MIB),
            zram_orig_bytes: Some(339 * MIB),
            zram_compr_bytes: Some(100 * MIB),
            psi: Some(PsiSample {
                cpu_avg10_bps: 12,
                ..PsiSample::default()
            }),
        },
        disks: vec![DiskSample {
            name: "nvme0n1".into(),
            model: Some("SK hynix BC711".into()),
            read_bytes_per_s: Some(0),
            write_bytes_per_s: Some(nvme_write),
            read_iops: Some(0),
            write_iops: Some(nvme_write / 4_096),
            window_write_bytes_per_s: Some(nvme_write),
            window_s: 60,
        }],
        network: NetworkSample {
            links: vec![LinkSample {
                name: "enp3s0".into(),
                kind: LinkKind::Wired,
                up: true,
                speed_mbps: Some(2_500),
                rx_bytes_per_s: Some(1_500),
                tx_bytes_per_s: Some(900),
            }],
            bind: BindObservation::NotListening,
            tunnel_up: Some(true),
        },
        collector: CollectorSample {
            data_dir: "/var/lib/fabrico11y/collector".into(),
            heartbeat_unix_s: Some(NOW_MS / 1_000 - 12),
            live_state: LiveStateStatus::Read {
                updated_at_unix_ms: NOW_MS - 2_000,
            },
            spindle: SpindleStatus::Off("live cursor not ready".into()),
            rss_bytes: Some(41 * MIB),
            open_fds: Some(23),
            dropped_events: Some(0),
            shedding: Some(false),
            write_bytes_per_s: Some(nvme_write),
            olap_bytes: Some(212 * MIB),
            olap_files: Some(96),
            ..CollectorSample::default()
        },
        ..FlightDeckSample::default()
    }
}

fn serving(used_mib: u64, epp: &str) -> FlightDeckSample {
    let mut signals = SignalSet::default();
    for (key, value) in [
        ("ttft_us", 182_400.0),
        ("ai.inference.tpot_ms", 14.2),
        ("ai.inference.queue_wait_ms", 0.6),
        ("ai.inference.kv_cache_utilization", 0.42),
        ("inter_burst_p50_us", 9_800.0),
        ("draft_accepted_tau_micro", 3_650_000.0),
        ("active_capsule_epoch", 17.0),
        ("t2_nvme_cold_fetches", 12.0),
        ("t2_queue_slack_skipped", 36.0),
        ("turn_gpu_nvml_uj", 3_900_000.0),
        ("turn_cpu_rapl_uj", 3_400_000.0),
        ("acumen.t0_hits", 912.0),
        ("acumen.t1_hits", 76.0),
        ("acumen.t2_hits", 12.0),
    ] {
        signals.record(key, SignalValue::Number(value), NOW_MS - 1_000);
    }
    for (key, value) in [
        ("model_id", "clotho-8b"),
        ("acumen.d8_hash", "5f1e0c9a77b34d21"),
        ("hexcore.warrant_status", "Verified"),
    ] {
        signals.record(key, SignalValue::Text(value.into()), NOW_MS - 1_000);
    }
    let base = idle(0);
    FlightDeckSample {
        gpu: Some(gpu(1_350, 21_000, used_mib)),
        cpu: CpuSample {
            rapl_mw: Some(18_500),
            epp: Some(epp.into()),
            ..base.cpu
        },
        network: NetworkSample {
            bind: BindObservation::AuthenticatedMesh,
            ..base.network
        },
        collector: CollectorSample {
            acumen_running: true,
            spindle: SpindleStatus::Live {
                observed_through: 4_821,
                records_per_min: Some(30),
                gap: None,
            },
            ..base.collector
        },
        signals,
        ..base
    }
}

fn stale() -> FlightDeckSample {
    let base = idle(0);
    FlightDeckSample {
        collector: CollectorSample {
            data_dir: base.collector.data_dir,
            heartbeat_unix_s: Some(NOW_MS / 1_000 - 300),
            live_state: LiveStateStatus::Unreadable("the file is cut short".into()),
            ..CollectorSample::default()
        },
        ..base
    }
}

/// The brief's six states. The fourth holds both a WARN and a CRIT reading, so
/// it takes two entries.
pub fn states() -> Vec<State> {
    vec![
        State {
            name: "idle_parked_clean",
            sample: idle(0),
            badges: ["IDLE", "OK", "IDLE", "OK", "OK"],
            shows: &[
                "g15-01",
                "IDLE PARKED · 0 MiB VRAM",
                "0/4096 MiB",
                "13.2 W = GPU 9.0 W + CPU 4.2 W",
                "210 MHz",
                "bal_perf",
                "3.39x",
                "clean",
                "0 active",
            ],
            hides: &["WARN", "CRIT", "first token"],
        },
        State {
            name: "idle_with_ssd_write_leak",
            sample: idle(276 * 1024),
            badges: ["IDLE", "WARN", "IDLE", "OK", "OK"],
            shows: &["edge-flash-zero is broken", "276 KiB/s", "IDLE PARKED"],
            hides: &["CRIT"],
        },
        State {
            name: "serving_clotho_healthy",
            sample: serving(2_800, "performance"),
            badges: ["OK"; 5],
            shows: &[
                "SERVING",
                "2800/4096 MiB OK",
                "1,296 MiB free",
                "39.5 W = GPU 21.0 W + CPU 18.5 W",
                "1,350/1,350 MHz",
                "3.65",
                "912/76/12",
                "clotho-8b",
                "Verified",
                "in use",
            ],
            hides: &["WARN", "CRIT", "IDLE"],
        },
        State {
            name: "serving_vram_warn_and_epp_drift",
            sample: serving(3_484, "balance_performance"),
            badges: ["WARN", "WARN", "OK", "OK", "OK"],
            shows: &["3484/4096 MiB WARN", "612 MiB of VRAM is free", EPP_DRIFT],
            hides: &["MiB OK", "CRIT"],
        },
        State {
            name: "serving_vram_crit_and_epp_drift",
            sample: serving(3_900, "balance_performance"),
            badges: ["WARN", "CRIT", "OK", "OK", "OK"],
            shows: &["3900/4096 MiB CRIT", "196 MiB of VRAM is free", EPP_DRIFT],
            hides: &["MiB OK"],
        },
        State {
            name: "stale_watchdog_and_corrupt_state",
            sample: stale(),
            badges: ["IDLE", "OK", "IDLE", "OK", "CRIT"],
            shows: &["STALE", "5m", "corrupt", "0/4096 MiB"],
            hides: &["212.0 MiB", "41.0 MiB"],
        },
        State {
            name: "explicit_demo_flag",
            sample: demo_flight_deck_sample(),
            badges: ["OK"; 5],
            shows: &["DEMO MODE", "demo-host"],
            hides: &["g15-01"],
        },
    ]
}

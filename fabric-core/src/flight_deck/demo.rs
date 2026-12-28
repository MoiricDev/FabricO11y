//! Invented readings for `fabric flight-deck --demo`. Every other path reads the host.

use super::sample::{
    BindObservation, CollectorSample, CoreSample, CpuSample, DiskSample, EnergySample,
    FlightDeckSample, GpuSample, HistorySample, LinkKind, LinkSample, LiveStateStatus,
    MemorySample, MountSample, NetworkSample, PsiSample, SignalSet, SignalValue, SpindleStatus,
    WriterSample,
};
use crate::conventions as c;

const GIB: u64 = 1024 * 1024 * 1024;

fn demo_signals(at: i64) -> SignalSet {
    let mut signals = SignalSet::default();
    for (key, value) in [
        (c::AI_INFERENCE_TTFT_MS, 182.4),
        (c::AI_INFERENCE_TPOT_MS, 14.2),
        (c::AI_INFERENCE_QUEUE_WAIT_MS, 0.6),
        (c::AI_INFERENCE_KV_CACHE_UTILIZATION, 0.42),
        ("inter_burst_p50_us", 9_800.0),
        ("draft_accepted_tau_micro", 3_650_000.0),
        ("active_capsule_epoch", 17.0),
        ("t2_nvme_cold_fetches", 12.0),
        ("t2_queue_slack_skipped", 36.0),
        ("turn_gpu_nvml_uj", 3_900_000.0),
        ("turn_cpu_rapl_uj", 3_400_000.0),
        (c::ACUMEN_T0_HITS, 912.0),
        (c::ACUMEN_T1_HITS, 76.0),
        (c::ACUMEN_T2_HITS, 12.0),
        (c::ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM, 912_000.0),
        (c::ACUMEN_QUEST_KV_RATIO_PPM, 384_000.0),
        (c::ACUMEN_TOP32_ENTROPY_UNATS, 1_284_000.0),
        (c::ACUMEN_ROUTER_DISPERSION_PPM, 71_000.0),
        (c::ACUMEN_VSA_CYCLE_Q16, 49_152.0),
        (c::ACUMEN_L2_PERSIST_BYTES, 1_441_792.0),
        (c::ENERGY_JOULES_PER_TOKEN_UJ, 298_000.0),
        (c::ENERGY_JOULES_PER_WARRANT_UJ, 7_300_000.0),
        (c::ENGRAM_NVME_PREFETCH_US, 165.0),
        (c::ENGRAM_OVERLAP_HIDDEN_PCT, 95.2),
        (c::IMPRINT_DELTA_NLL_UB_UNATS, -1_200.0),
        (c::MESH_RTT_US, 410.0),
        (c::MESH_FALLBACK_T2_COUNT, 0.0),
        (c::HARDWARE_QUARANTINED_PAGES, 0.0),
    ] {
        signals.record(key, SignalValue::Number(value), at);
    }
    for (key, value) in [
        ("model_id", "demo-model"),
        (c::SILICON_PHASE, "decode"),
        (c::ACUMEN_D8_HASH, "d8d8d8d8d8d8d8d8"),
        (c::ACUMEN_LORA_SHA256, "10ada10ada10ada1"),
        (c::HEXCORE_WARRANT_STATUS, "Verified"),
        (c::HEXCORE_VOC_ACTION, "accept"),
        (c::IMPRINT_CANARY_VERDICT, "pass"),
        (c::MESH_TOPLOC_VERDICT, "match"),
    ] {
        signals.record(key, SignalValue::Text(value.into()), at);
    }
    signals
}

/// A fixed, invented appliance that is serving normally.
#[must_use]
pub fn demo_flight_deck_sample() -> FlightDeckSample {
    let now_unix_ms = 1_798_477_200_000;
    let wave = |base: u64, swing: u64| -> Vec<u64> {
        (0..60_u64)
            .map(|i| base + swing * ((i * 7) % 11) / 10)
            .collect()
    };
    FlightDeckSample {
        now_unix_ms,
        demo: true,
        hostname: Some("demo-host".into()),
        gpu: Some(GpuSample {
            name: Some("Demo GPU".into()),
            asleep: false,
            sm_clock_mhz: Some(1_350),
            mem_clock_mhz: Some(5_501),
            util_pct: Some(71),
            temp_c: Some(58),
            power_mw: Some(21_000),
            vram_used_mib: Some(2_800),
            vram_total_mib: Some(4_096),
            pcie_gen: Some(3),
            pcie_width: Some(8),
            clock_event_bits: Some(0x2),
            bar1_mib: Some(4_096),
        }),
        gpu_unavailable: None,
        cpu: CpuSample {
            rapl_mw: Some(18_500),
            driver: Some("amd-pstate-epp".into()),
            epp: Some("performance".into()),
            util_bps: Some(2_340),
            temp_c: Some(64),
            cores: (0..16)
                .map(|id| CoreSample {
                    id,
                    util_bps: Some(900 + (id * 677) % 5_000),
                    freq_mhz: Some(3_200 + (id * 53) % 900),
                })
                .collect(),
        },
        memory: MemorySample {
            total_bytes: Some(71 * GIB / 10),
            available_bytes: Some(34 * GIB / 10),
            swap_total_bytes: Some(35 * GIB / 10),
            swap_used_bytes: Some(GIB / 4),
            zram_orig_bytes: Some(339 * 1024 * 1024),
            zram_compr_bytes: Some(100 * 1024 * 1024),
            psi: Some(PsiSample {
                cpu_avg10_bps: 210,
                cpu_avg60_bps: 180,
                ..PsiSample::default()
            }),
        },
        disks: vec![DiskSample {
            name: "nvme0n1".into(),
            model: Some("Demo NVMe".into()),
            read_bytes_per_s: Some(18 * 1024 * 1024),
            write_bytes_per_s: Some(0),
            read_iops: Some(140),
            write_iops: Some(0),
            window_write_bytes_per_s: Some(0),
            window_s: 60,
        }],
        mounts: vec![MountSample {
            path: "/".into(),
            used_bytes: 84 * GIB,
            total_bytes: 468 * GIB,
        }],
        network: NetworkSample {
            links: vec![
                LinkSample {
                    name: "enp0s1".into(),
                    kind: LinkKind::Wired,
                    up: true,
                    speed_mbps: Some(2_500),
                    rx_bytes_per_s: Some(1_200_000),
                    tx_bytes_per_s: Some(800_000),
                },
                LinkSample {
                    name: "wg-demo".into(),
                    kind: LinkKind::Mesh,
                    up: true,
                    speed_mbps: None,
                    rx_bytes_per_s: Some(90_000),
                    tx_bytes_per_s: Some(70_000),
                },
            ],
            bind: BindObservation::AuthenticatedMesh,
            tunnel_up: Some(true),
        },
        collector: CollectorSample {
            data_dir: "no files are read in demo mode".into(),
            heartbeat_unix_s: Some(now_unix_ms / 1_000 - 14),
            live_state: LiveStateStatus::Read {
                updated_at_unix_ms: now_unix_ms - 2_000,
            },
            spindle: SpindleStatus::Live {
                observed_through: 48_210,
                records_per_min: Some(120),
                gap: None,
            },
            rss_bytes: Some(41 * 1024 * 1024),
            open_fds: Some(23),
            dropped_events: Some(0),
            shedding: Some(false),
            write_bytes_per_s: Some(0),
            olap_bytes: Some(212 * 1024 * 1024),
            olap_files: Some(96),
            acumen_running: true,
            writers: vec![WriterSample {
                name: "fabrico11y".into(),
                write_bytes_per_s: 0,
            }],
            changes: Vec::new(),
        },
        signals: demo_signals(now_unix_ms - 3_000),
        history: HistorySample {
            step_s: 2,
            total_mw: wave(36_000, 5_000),
            vram_used_mib: vec![2_800; 60],
            nvme_write_bytes_per_s: vec![0; 60],
            gpu_util_pct: wave(60, 20),
        },
        energy: EnergySample {
            gpu_uj: 2_520_000_000,
            cpu_uj: 2_220_000_000,
            elapsed_s: 120,
        },
    }
}

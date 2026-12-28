#![forbid(unsafe_code)]
//! Sans-I/O view model for the live edge appliance flight deck (`fabric flight-deck`).
//!
//! An adapter behind [`TelemetrySourcePort`] fills a [`FlightDeckSample`] with
//! what it could read. [`project_flight_deck`] turns that sample into a
//! [`FlightDeckView`]. A field that was not read stays `None` and is shown as a
//! dash. Nothing in this module supplies a value for a missing reading.

mod demo;
mod format;
mod project;
mod project_custody;
mod project_inference;
mod project_memory;
mod project_o11y;
mod project_silicon;
mod sample;
mod view;

pub use demo::demo_flight_deck_sample;
pub use project::project_flight_deck;
pub use sample::{
    BindObservation, CollectorSample, CoreSample, CpuSample, DiskSample, EnergySample,
    FlightDeckSample, GpuSample, HistorySample, LinkKind, LinkSample, LiveStateStatus,
    MemorySample, MountSample, NetworkSample, PsiSample, SignalReading, SignalSet, SignalValue,
    SpindleStatus, WriterSample,
};
pub use view::{
    DetailGroup, Field, FlightDeckView, Gauge, Health, PowerState, Section, Tone, TopStrip, Trend,
};

/// Free VRAM a healthy serving appliance keeps available (`1,000 MiB`).
pub const SERVING_VRAM_FLOOR_MIB: u64 = 1_000;
/// Clock at which the RTX 3050 Ti Mobile does the most work per joule.
pub const EFFICIENT_GPU_CLOCK_MHZ: u32 = 1_350;
/// Cgroup memory cap for the appliance workload (`6.5 GiB`).
pub const HOST_RAM_CAP_BYTES: u64 = 13 * 512 * 1024 * 1024;
/// Idle NVMe write rate at which `edge-flash-zero` is reported as broken (`1 KiB/s`).
pub const IDLE_WRITE_LIMIT_BYTES_PER_S: u64 = 1_024;
/// Oldest Spindle reading still shown as current (`120 s`).
pub const SIGNAL_FRESH_MS: i64 = 120_000;

/// Read-only source of flight deck samples.
///
/// Implementations must not write to the collector's files or to the host.
pub trait TelemetrySourcePort {
    /// Takes one sample. Anything unreadable is left empty, never estimated.
    fn sample(&mut self) -> FlightDeckSample;
}

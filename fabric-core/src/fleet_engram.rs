//! Sans-I/O Wave 10 multi-slot Colab fleet saturation, `Engram` direct-I/O
//! overlap, and exact microjoule (`uJ`) <-> floating-point Joule (`J`)
//! verified-task energy telemetry aggregation and alerting.
//!
//! Matches Signet's `EnergyJoules` (`1 J = 1,000,000 uJ`) conversion bounds
//! byte-for-byte with zero filesystem, socket, clock, or async dependencies.

use crate::anomaly::Severity;
use crate::conventions::{
    ENERGY_JOULES_PER_VERIFIED_TASK, ENERGY_JOULES_PER_VERIFIED_TASK_UJ, ENGRAM_NVME_PREFETCH_US,
    ENGRAM_OVERLAP_HIDDEN_PCT, ENGRAM_PAGE_CACHE_DELTA_BYTES, FLEET_ACTIVE_SLOTS, FLEET_CU_BURNED,
    FOUNDRY_ACHIEVED_TFLOPS, FOUNDRY_HBM_BW_GBPS, FOUNDRY_VRAM_ACTIVE_BYTES,
};
use crate::fast_sketch::FastDDSketch;
use crate::model::{LogRecord, MetricPoint};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Exact conversion factor from joules to microjoules (`1 J = 1,000,000 uJ`).
pub const MICROJOULES_PER_JOULE: u64 = 1_000_000;

/// Default multi-slot Colab fleet compute-unit ceiling (`1,000 CU`).
pub const FLEET_CU_CEILING: f64 = 1_000.0;

/// Largest IEEE-754 `f64` value strictly `<= u64::MAX` without rounding up to `2^64`.
const MAX_SAFE_U64_F64: f64 = 18_446_744_073_709_550_592.0;

/// Exact integer energy measurement stored in microjoules (`uJ`), matching
/// Signet's `signet-kernel::telemetry::EnergyJoules` contract.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct EnergyMicroJoules {
    microjoules: u64,
}

impl EnergyMicroJoules {
    /// Wraps an exact integer count of microjoules (`O(1)`).
    #[must_use]
    pub const fn from_microjoules(microjoules: u64) -> Self {
        Self { microjoules }
    }

    /// Returns the exact stored energy in microjoules (`O(1)`).
    #[must_use]
    pub const fn as_microjoules(self) -> u64 {
        self.microjoules
    }

    /// Converts a non-negative finite `f64` value in joules to nearest microjoule (`uJ`).
    /// Rejects `NaN`, infinities, negative values, and values overflowing `u64::MAX` microjoules (`O(1)`).
    pub fn from_joules_f64(joules: f64) -> Result<Self, &'static str> {
        if !joules.is_finite() {
            return Err("energy in joules must be finite");
        }
        if joules < 0.0 {
            return Err("energy in joules must be non-negative");
        }
        let scaled = joules * (MICROJOULES_PER_JOULE as f64);
        if !scaled.is_finite() || scaled > MAX_SAFE_U64_F64 {
            return Err("energy in microjoules overflows u64");
        }
        let rounded = (scaled + 0.5) as u64;
        Ok(Self {
            microjoules: rounded,
        })
    }

    /// Returns the energy value as floating-point joules (`J`) (`O(1)`).
    #[must_use]
    pub fn as_joules_f64(self) -> f64 {
        (self.microjoules as f64) / (MICROJOULES_PER_JOULE as f64)
    }

    /// Checked addition in microjoules (`O(1)`).
    #[must_use]
    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.microjoules.checked_add(rhs.microjoules) {
            Some(microjoules) => Some(Self { microjoules }),
            None => None,
        }
    }

    /// Checked subtraction in microjoules (`O(1)`).
    #[must_use]
    pub const fn checked_sub(self, rhs: Self) -> Option<Self> {
        match self.microjoules.checked_sub(rhs.microjoules) {
            Some(microjoules) => Some(Self { microjoules }),
            None => None,
        }
    }
}

/// Normalized Wave 10 multi-slot Colab fleet, `Engram` overlap, and verified-task energy sample.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FleetEngramSample {
    pub timestamp_ms: i64,
    pub foundry_achieved_tflops: Option<f64>,
    pub foundry_hbm_bw_gbps: Option<f64>,
    pub foundry_vram_active_bytes: Option<u64>,
    pub fleet_active_slots: Option<u64>,
    pub fleet_cu_burned: Option<f64>,
    pub engram_overlap_hidden_pct: Option<f64>,
    pub engram_nvme_prefetch_us: Option<f64>,
    pub engram_page_cache_delta_bytes: Option<u64>,
    pub energy_joules_per_verified_task_uj: Option<u64>,
}

impl FleetEngramSample {
    /// Returns `true` when at least one Wave 10 field is populated (`O(1)`).
    #[must_use]
    pub fn has_any(&self) -> bool {
        self.foundry_achieved_tflops.is_some()
            || self.foundry_hbm_bw_gbps.is_some()
            || self.foundry_vram_active_bytes.is_some()
            || self.fleet_active_slots.is_some()
            || self.fleet_cu_burned.is_some()
            || self.engram_overlap_hidden_pct.is_some()
            || self.engram_nvme_prefetch_us.is_some()
            || self.engram_page_cache_delta_bytes.is_some()
            || self.energy_joules_per_verified_task_uj.is_some()
    }

    /// Extracts a Wave 10 sample from a single [`MetricPoint`] (`O(1)`).
    #[must_use]
    pub fn from_metric_point(point: &MetricPoint) -> Option<Self> {
        if !point.value.is_finite() {
            return None;
        }
        let mut sample = Self {
            timestamp_ms: point.timestamp_ms,
            ..Default::default()
        };
        match point.name.as_str() {
            FOUNDRY_ACHIEVED_TFLOPS if point.value >= 0.0 => {
                sample.foundry_achieved_tflops = Some(point.value);
            }
            FOUNDRY_HBM_BW_GBPS if point.value >= 0.0 => {
                sample.foundry_hbm_bw_gbps = Some(point.value);
            }
            FOUNDRY_VRAM_ACTIVE_BYTES if point.value >= 0.0 => {
                sample.foundry_vram_active_bytes = f64_to_u64_exact_floor(point.value);
            }
            FLEET_ACTIVE_SLOTS if point.value >= 0.0 => {
                sample.fleet_active_slots = f64_to_u64_exact_floor(point.value);
            }
            FLEET_CU_BURNED if point.value >= 0.0 => {
                sample.fleet_cu_burned = Some(point.value);
            }
            ENGRAM_OVERLAP_HIDDEN_PCT if point.value >= 0.0 => {
                sample.engram_overlap_hidden_pct = Some(point.value);
            }
            ENGRAM_NVME_PREFETCH_US if point.value >= 0.0 => {
                sample.engram_nvme_prefetch_us = Some(point.value);
            }
            ENGRAM_PAGE_CACHE_DELTA_BYTES if point.value >= 0.0 => {
                sample.engram_page_cache_delta_bytes = f64_to_u64_exact_floor(point.value);
            }
            ENERGY_JOULES_PER_VERIFIED_TASK_UJ if point.value >= 0.0 => {
                sample.energy_joules_per_verified_task_uj = f64_to_u64_exact_floor(point.value);
            }
            ENERGY_JOULES_PER_VERIFIED_TASK => {
                if let Ok(e) = EnergyMicroJoules::from_joules_f64(point.value) {
                    sample.energy_joules_per_verified_task_uj = Some(e.as_microjoules());
                }
            }
            _ => return None,
        }
        sample.has_any().then_some(sample)
    }

    /// Extracts a Wave 10 sample from a [`LogRecord`]'s `attributes_json` (`O(K)`).
    #[must_use]
    pub fn from_log_record(record: &LogRecord) -> Option<Self> {
        let trimmed = record.attributes_json.trim();
        if trimmed.is_empty() || trimmed == "{}" {
            return None;
        }
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
        else {
            return None;
        };
        let mut attrs = BTreeMap::new();
        for (k, v) in map {
            match v {
                serde_json::Value::String(s) => {
                    attrs.insert(k, s);
                }
                serde_json::Value::Number(n) => {
                    attrs.insert(k, n.to_string());
                }
                serde_json::Value::Bool(b) => {
                    attrs.insert(k, b.to_string());
                }
                _ => {}
            }
        }
        Self::from_attributes(record.timestamp_ms, &attrs)
    }

    /// Extracts a Wave 10 sample from a normalized string attribute map (`O(log K)`).
    #[must_use]
    pub fn from_attributes(timestamp_ms: i64, attrs: &BTreeMap<String, String>) -> Option<Self> {
        let mut sample = Self {
            timestamp_ms,
            ..Default::default()
        };
        sample.foundry_achieved_tflops = parse_nonneg_f64(attrs, FOUNDRY_ACHIEVED_TFLOPS);
        sample.foundry_hbm_bw_gbps = parse_nonneg_f64(attrs, FOUNDRY_HBM_BW_GBPS);
        sample.foundry_vram_active_bytes = parse_u64_attr(attrs, FOUNDRY_VRAM_ACTIVE_BYTES);
        sample.fleet_active_slots = parse_u64_attr(attrs, FLEET_ACTIVE_SLOTS);
        sample.fleet_cu_burned = parse_nonneg_f64(attrs, FLEET_CU_BURNED);
        sample.engram_overlap_hidden_pct = parse_nonneg_f64(attrs, ENGRAM_OVERLAP_HIDDEN_PCT);
        sample.engram_nvme_prefetch_us = parse_nonneg_f64(attrs, ENGRAM_NVME_PREFETCH_US);
        sample.engram_page_cache_delta_bytes = parse_u64_attr(attrs, ENGRAM_PAGE_CACHE_DELTA_BYTES);
        sample.energy_joules_per_verified_task_uj =
            parse_u64_attr(attrs, ENERGY_JOULES_PER_VERIFIED_TASK_UJ).or_else(|| {
                parse_nonneg_f64(attrs, ENERGY_JOULES_PER_VERIFIED_TASK)
                    .and_then(|j| EnergyMicroJoules::from_joules_f64(j).ok())
                    .map(EnergyMicroJoules::as_microjoules)
            });
        sample.has_any().then_some(sample)
    }
}

/// Alert variant emitted by [`FleetEngramAggregator`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FleetEngramAlertKind {
    CuCeilingExceeded {
        cu_burned: f64,
        ceiling: f64,
    },
    EngramPageCacheBounce {
        max_delta_bytes: u64,
        bounce_events: u64,
    },
}

/// Structured Wave 10 alert ready for CLI drift surfacing or MCP/JSON reporting.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FleetEngramAlert {
    pub kind: FleetEngramAlertKind,
    pub severity: Severity,
    pub target: String,
    pub summary: String,
    pub metric_value: f64,
    pub threshold_value: f64,
}

/// Aggregated multi-slot Colab fleet saturation, `Engram` direct-I/O overlap,
/// and verified-task energy summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FleetEngramSummary {
    pub samples: u64,
    pub max_achieved_tflops: Option<f64>,
    pub mean_achieved_tflops: Option<f64>,
    pub max_hbm_bw_gbps: Option<f64>,
    pub mean_hbm_bw_gbps: Option<f64>,
    pub max_vram_active_bytes: u64,
    pub max_active_slots: u64,
    pub max_cu_burned: f64,
    pub cu_ceiling: f64,
    pub cu_ceiling_breached: bool,
    pub min_engram_overlap_hidden_pct: Option<f64>,
    pub mean_engram_overlap_hidden_pct: Option<f64>,
    pub engram_nvme_prefetch_us_p95: Option<f64>,
    pub max_engram_nvme_prefetch_us: Option<f64>,
    pub engram_page_cache_bounce_events: u64,
    pub max_engram_page_cache_delta_bytes: u64,
    pub engram_page_cache_bounce_detected: bool,
    pub energy_joules_per_verified_task_p50: Option<f64>,
    pub energy_joules_per_verified_task_mean_uj: Option<u64>,
    pub energy_joules_per_verified_task_total_uj: u64,
    pub energy_verified_task_samples: u64,
    pub alerts: Vec<FleetEngramAlert>,
}

impl Default for FleetEngramSummary {
    fn default() -> Self {
        Self {
            samples: 0,
            max_achieved_tflops: None,
            mean_achieved_tflops: None,
            max_hbm_bw_gbps: None,
            mean_hbm_bw_gbps: None,
            max_vram_active_bytes: 0,
            max_active_slots: 0,
            max_cu_burned: 0.0,
            cu_ceiling: FLEET_CU_CEILING,
            cu_ceiling_breached: false,
            min_engram_overlap_hidden_pct: None,
            mean_engram_overlap_hidden_pct: None,
            engram_nvme_prefetch_us_p95: None,
            max_engram_nvme_prefetch_us: None,
            engram_page_cache_bounce_events: 0,
            max_engram_page_cache_delta_bytes: 0,
            engram_page_cache_bounce_detected: false,
            energy_joules_per_verified_task_p50: None,
            energy_joules_per_verified_task_mean_uj: None,
            energy_joules_per_verified_task_total_uj: 0,
            energy_verified_task_samples: 0,
            alerts: Vec::new(),
        }
    }
}

impl FleetEngramSummary {
    /// Returns `true` when CU burn stays below ceiling and zero Engram page-cache bounces occurred (`O(1)`).
    #[must_use]
    pub fn is_healthy(&self) -> bool {
        !self.cu_ceiling_breached && !self.engram_page_cache_bounce_detected
    }
}

/// Streaming `O(1)`-per-sample aggregator for Wave 10 fleet saturation, `Engram`
/// direct-I/O overlap, and exact microjoule verified-task energy telemetry.
#[derive(Debug, Clone)]
pub struct FleetEngramAggregator {
    cu_ceiling: f64,
    samples: u64,
    tflops_sum: f64,
    tflops_count: u64,
    tflops_max: Option<f64>,
    hbm_sum: f64,
    hbm_count: u64,
    hbm_max: Option<f64>,
    max_vram_active_bytes: u64,
    max_active_slots: u64,
    max_cu_burned: f64,
    overlap_sum: f64,
    overlap_count: u64,
    overlap_min: Option<f64>,
    prefetch_sketch: FastDDSketch<512>,
    prefetch_max: Option<f64>,
    page_cache_bounce_events: u64,
    max_page_cache_delta_bytes: u64,
    energy_sketch: FastDDSketch<512>,
    energy_total_uj: u128,
    energy_samples: u64,
}

impl Default for FleetEngramAggregator {
    fn default() -> Self {
        Self::new()
    }
}

impl FleetEngramAggregator {
    /// Constructs a new aggregator with the default `1,000 CU` ceiling (`O(1)`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_cu_ceiling(FLEET_CU_CEILING)
    }

    /// Constructs an aggregator with an explicit positive compute-unit ceiling (`O(1)`).
    #[must_use]
    pub fn with_cu_ceiling(cu_ceiling: f64) -> Self {
        let ceiling = if cu_ceiling.is_finite() && cu_ceiling > 0.0 {
            cu_ceiling
        } else {
            FLEET_CU_CEILING
        };
        Self {
            cu_ceiling: ceiling,
            samples: 0,
            tflops_sum: 0.0,
            tflops_count: 0,
            tflops_max: None,
            hbm_sum: 0.0,
            hbm_count: 0,
            hbm_max: None,
            max_vram_active_bytes: 0,
            max_active_slots: 0,
            max_cu_burned: 0.0,
            overlap_sum: 0.0,
            overlap_count: 0,
            overlap_min: None,
            prefetch_sketch: FastDDSketch::<512>::default(),
            prefetch_max: None,
            page_cache_bounce_events: 0,
            max_page_cache_delta_bytes: 0,
            energy_sketch: FastDDSketch::<512>::default(),
            energy_total_uj: 0,
            energy_samples: 0,
        }
    }

    /// Ingests one typed [`FleetEngramSample`] in `O(1)` time and `O(1)` auxiliary space.
    pub fn observe(&mut self, sample: &FleetEngramSample) {
        if !sample.has_any() {
            return;
        }
        self.samples = self.samples.saturating_add(1);

        if let Some(tf) = sample.foundry_achieved_tflops
            && tf.is_finite()
            && tf >= 0.0
        {
            self.tflops_sum += tf;
            self.tflops_count = self.tflops_count.saturating_add(1);
            self.tflops_max = Some(self.tflops_max.map_or(tf, |m| m.max(tf)));
        }
        if let Some(bw) = sample.foundry_hbm_bw_gbps
            && bw.is_finite()
            && bw >= 0.0
        {
            self.hbm_sum += bw;
            self.hbm_count = self.hbm_count.saturating_add(1);
            self.hbm_max = Some(self.hbm_max.map_or(bw, |m| m.max(bw)));
        }
        if let Some(vram) = sample.foundry_vram_active_bytes {
            self.max_vram_active_bytes = self.max_vram_active_bytes.max(vram);
        }
        if let Some(slots) = sample.fleet_active_slots {
            self.max_active_slots = self.max_active_slots.max(slots);
        }
        if let Some(cu) = sample.fleet_cu_burned
            && cu.is_finite()
            && cu >= 0.0
        {
            self.max_cu_burned = self.max_cu_burned.max(cu);
        }
        if let Some(ov) = sample.engram_overlap_hidden_pct
            && ov.is_finite()
            && ov >= 0.0
        {
            self.overlap_sum += ov;
            self.overlap_count = self.overlap_count.saturating_add(1);
            self.overlap_min = Some(self.overlap_min.map_or(ov, |m| m.min(ov)));
        }
        if let Some(us) = sample.engram_nvme_prefetch_us
            && us.is_finite()
            && us >= 0.0
        {
            self.prefetch_sketch.insert(us);
            self.prefetch_max = Some(self.prefetch_max.map_or(us, |m| m.max(us)));
        }
        if let Some(delta) = sample.engram_page_cache_delta_bytes {
            self.max_page_cache_delta_bytes = self.max_page_cache_delta_bytes.max(delta);
            if delta > 0 {
                self.page_cache_bounce_events = self.page_cache_bounce_events.saturating_add(1);
            }
        }
        if let Some(uj) = sample.energy_joules_per_verified_task_uj {
            self.energy_total_uj = self.energy_total_uj.saturating_add(u128::from(uj));
            self.energy_samples = self.energy_samples.saturating_add(1);
            let joules = EnergyMicroJoules::from_microjoules(uj).as_joules_f64();
            self.energy_sketch.insert(joules);
        }
    }

    /// Ingests a [`MetricPoint`] if its metric name belongs to the Wave 10 schema (`O(1)`).
    pub fn observe_metric(&mut self, point: &MetricPoint) -> bool {
        if let Some(sample) = FleetEngramSample::from_metric_point(point) {
            self.observe(&sample);
            true
        } else {
            false
        }
    }

    /// Ingests a [`LogRecord`] if its `attributes_json` contains Wave 10 telemetry (`O(K)`).
    pub fn observe_log(&mut self, record: &LogRecord) -> bool {
        if let Some(sample) = FleetEngramSample::from_log_record(record) {
            self.observe(&sample);
            true
        } else {
            false
        }
    }

    /// Ingests a pre-parsed attribute map if it contains Wave 10 telemetry (`O(log K)`).
    pub fn observe_attributes(
        &mut self,
        timestamp_ms: i64,
        attrs: &BTreeMap<String, String>,
    ) -> bool {
        if let Some(sample) = FleetEngramSample::from_attributes(timestamp_ms, attrs) {
            self.observe(&sample);
            true
        } else {
            false
        }
    }

    /// Produces the immutable [`FleetEngramSummary`] including deterministic threshold alerts (`O(1)`).
    #[must_use]
    pub fn finish(&self) -> FleetEngramSummary {
        let cu_ceiling_breached = self.max_cu_burned >= self.cu_ceiling;
        let engram_page_cache_bounce_detected = self.max_page_cache_delta_bytes > 0;

        let mut alerts = Vec::new();
        if cu_ceiling_breached {
            alerts.push(FleetEngramAlert {
                kind: FleetEngramAlertKind::CuCeilingExceeded {
                    cu_burned: self.max_cu_burned,
                    ceiling: self.cu_ceiling,
                },
                severity: Severity::Critical,
                target: "fleet:cu_burned".into(),
                summary: format!(
                    "Colab fleet compute-unit ceiling reached ({:.2} CU >= {:.2} CU ceiling across {} peak slots)",
                    self.max_cu_burned, self.cu_ceiling, self.max_active_slots
                ),
                metric_value: self.max_cu_burned,
                threshold_value: self.cu_ceiling,
            });
        }
        if engram_page_cache_bounce_detected {
            alerts.push(FleetEngramAlert {
                kind: FleetEngramAlertKind::EngramPageCacheBounce {
                    max_delta_bytes: self.max_page_cache_delta_bytes,
                    bounce_events: self.page_cache_bounce_events,
                },
                severity: Severity::Critical,
                target: "engram:page_cache_delta_bytes".into(),
                summary: format!(
                    "Engram direct-I/O page-cache bounce detected (max_delta={} B across {} event(s); expected 0 B)",
                    self.max_page_cache_delta_bytes, self.page_cache_bounce_events
                ),
                metric_value: self.max_page_cache_delta_bytes as f64,
                threshold_value: 0.0,
            });
        }

        let energy_total_u64 = u64::try_from(self.energy_total_uj).unwrap_or(u64::MAX);
        let energy_mean_uj = if self.energy_samples > 0 {
            let mean = self.energy_total_uj / u128::from(self.energy_samples);
            Some(u64::try_from(mean).unwrap_or(u64::MAX))
        } else {
            None
        };

        FleetEngramSummary {
            samples: self.samples,
            max_achieved_tflops: self.tflops_max,
            mean_achieved_tflops: (self.tflops_count > 0)
                .then(|| self.tflops_sum / (self.tflops_count as f64)),
            max_hbm_bw_gbps: self.hbm_max,
            mean_hbm_bw_gbps: (self.hbm_count > 0).then(|| self.hbm_sum / (self.hbm_count as f64)),
            max_vram_active_bytes: self.max_vram_active_bytes,
            max_active_slots: self.max_active_slots,
            max_cu_burned: self.max_cu_burned,
            cu_ceiling: self.cu_ceiling,
            cu_ceiling_breached,
            min_engram_overlap_hidden_pct: self.overlap_min,
            mean_engram_overlap_hidden_pct: (self.overlap_count > 0)
                .then(|| self.overlap_sum / (self.overlap_count as f64)),
            engram_nvme_prefetch_us_p95: self.prefetch_sketch.quantile(0.95),
            max_engram_nvme_prefetch_us: self.prefetch_max,
            engram_page_cache_bounce_events: self.page_cache_bounce_events,
            max_engram_page_cache_delta_bytes: self.max_page_cache_delta_bytes,
            engram_page_cache_bounce_detected,
            energy_joules_per_verified_task_p50: self.energy_sketch.quantile(0.50),
            energy_joules_per_verified_task_mean_uj: energy_mean_uj,
            energy_joules_per_verified_task_total_uj: energy_total_u64,
            energy_verified_task_samples: self.energy_samples,
            alerts,
        }
    }
}

fn f64_to_u64_exact_floor(v: f64) -> Option<u64> {
    if !v.is_finite() || v < 0.0 || v > MAX_SAFE_U64_F64 {
        return None;
    }
    Some(v as u64)
}

fn parse_nonneg_f64(attrs: &BTreeMap<String, String>, key: &str) -> Option<f64> {
    attrs
        .get(key)?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_u64_attr(attrs: &BTreeMap<String, String>, key: &str) -> Option<u64> {
    let raw = attrs.get(key)?;
    if let Ok(n) = raw.parse::<u64>() {
        return Some(n);
    }
    raw.parse::<f64>().ok().and_then(f64_to_u64_exact_floor)
}

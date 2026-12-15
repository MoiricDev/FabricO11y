//! Two-sided sequential Page-Hinkley / CUSUM regime-shift detector (`O(1)` time, `<= 64 B` state).

use serde::{Deserialize, Serialize};
use std::fmt;

/// Direction of a detected sequential regime shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShiftDirection {
    Up,
    Down,
}

impl fmt::Display for ShiftDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Up => f.write_str("up"),
            Self::Down => f.write_str("down"),
        }
    }
}

/// Regime-shift finding emitted when `PageHinkleyCusum` crosses its cumulative threshold.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RegimeShiftFinding {
    pub direction: ShiftDirection,
    pub shift_estimate: f64,
    pub cusum_score: f64,
    pub samples_since_onset: u64,
}

/// Metric-attributed regime-shift finding for `DriftContext` and `DriftReport`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedRegimeShift {
    pub metric: String,
    pub finding: RegimeShiftFinding,
}

/// Compact two-sided sequential Page-Hinkley / CUSUM detector (`<= 64` bytes, `Copy`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageHinkleyCusum {
    mean: f64,
    pos_cusum: f64,
    neg_cusum: f64,
    samples: u64,
    delta: f32,
    threshold: f32,
    warmup_samples: u32,
    pos_onset: u32,
    neg_onset: u32,
    baseline_samples: u32,
}

const _: () = assert!(std::mem::size_of::<PageHinkleyCusum>() <= 64);

impl Default for PageHinkleyCusum {
    fn default() -> Self {
        Self::new(0.5, 10.0, 5)
    }
}

impl PageHinkleyCusum {
    /// Creates a two-sided Page-Hinkley/CUSUM detector in `O(1)` time and `0 B` heap.
    #[must_use]
    pub fn new(delta: f64, threshold: f64, warmup_samples: u32) -> Self {
        let delta = if delta.is_finite() && delta >= 0.0 {
            delta as f32
        } else {
            0.5
        };
        let threshold = if threshold.is_finite() && threshold > 0.0 {
            threshold as f32
        } else {
            10.0
        };
        Self {
            mean: 0.0,
            pos_cusum: 0.0,
            neg_cusum: 0.0,
            samples: 0,
            delta,
            threshold,
            warmup_samples: warmup_samples.max(1),
            pos_onset: 0,
            neg_onset: 0,
            baseline_samples: 0,
        }
    }

    /// Incorporates one finite observation in `O(1)` time and `0 B` heap allocation.
    pub fn observe(&mut self, value: f64) -> Option<RegimeShiftFinding> {
        if !value.is_finite() {
            return None;
        }
        self.samples = self.samples.saturating_add(1);
        if self.samples == 1 {
            self.mean = value;
            self.baseline_samples = 1;
            return None;
        }

        let delta = f64::from(self.delta);
        let up_step = (value - self.mean) - delta;
        if self.pos_cusum + up_step > 0.0 {
            self.pos_cusum += up_step;
            self.pos_onset = self.pos_onset.saturating_add(1);
        } else {
            self.pos_cusum = 0.0;
            self.pos_onset = 0;
        }

        let down_step = (self.mean - value) - delta;
        if self.neg_cusum + down_step > 0.0 {
            self.neg_cusum += down_step;
            self.neg_onset = self.neg_onset.saturating_add(1);
        } else {
            self.neg_cusum = 0.0;
            self.neg_onset = 0;
        }

        self.baseline_samples = self.baseline_samples.saturating_add(1);
        let step = (value - self.mean) / f64::from(self.baseline_samples);
        if self.pos_cusum == 0.0 && self.neg_cusum == 0.0 {
            self.mean += step;
        } else {
            // Dampened baseline update prevents sustained step shifts from dragging mean before trigger.
            self.mean += 0.05 * step;
        }

        if self.samples >= u64::from(self.warmup_samples) {
            let threshold = f64::from(self.threshold);
            if self.pos_cusum >= threshold {
                let score = self.pos_cusum;
                let onset = self.pos_onset.max(1);
                let shift_estimate = (score / f64::from(onset)) + delta;
                self.reanchor(value);
                return Some(RegimeShiftFinding {
                    direction: ShiftDirection::Up,
                    shift_estimate,
                    cusum_score: score,
                    samples_since_onset: u64::from(onset),
                });
            }
            if self.neg_cusum >= threshold {
                let score = self.neg_cusum;
                let onset = self.neg_onset.max(1);
                let shift_estimate = -((score / f64::from(onset)) + delta);
                self.reanchor(value);
                return Some(RegimeShiftFinding {
                    direction: ShiftDirection::Down,
                    shift_estimate,
                    cusum_score: score,
                    samples_since_onset: u64::from(onset),
                });
            }
        }
        None
    }

    /// Resets all accumulated statistics in `O(1)` time and `0 B` heap.
    pub fn reset(&mut self) {
        self.mean = 0.0;
        self.pos_cusum = 0.0;
        self.neg_cusum = 0.0;
        self.samples = 0;
        self.pos_onset = 0;
        self.neg_onset = 0;
        self.baseline_samples = 0;
    }

    #[must_use]
    pub const fn samples(&self) -> u64 {
        self.samples
    }

    #[must_use]
    pub const fn baseline_mean(&self) -> f64 {
        self.mean
    }

    #[must_use]
    pub const fn pos_cusum(&self) -> f64 {
        self.pos_cusum
    }

    #[must_use]
    pub const fn neg_cusum(&self) -> f64 {
        self.neg_cusum
    }

    fn reanchor(&mut self, value: f64) {
        self.mean = value;
        self.baseline_samples = 1;
        self.pos_cusum = 0.0;
        self.neg_cusum = 0.0;
        self.pos_onset = 0;
        self.neg_onset = 0;
    }
}

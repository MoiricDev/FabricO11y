//! Single-pass Pébay `WelfordCovariance` and `StreamingBivariateAttribution` (`O(1)` time/space).

use serde::{Deserialize, Serialize};

/// Single-pass Pébay online covariance, Pearson correlation, and OLS slope estimator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct WelfordCovariance {
    count: u64,
    mean_x: f64,
    mean_y: f64,
    m2_x: f64,
    m2_y: f64,
    co_moment: f64,
}

impl WelfordCovariance {
    /// Creates an empty covariance accumulator in `O(1)` time and `0 B` heap.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            count: 0,
            mean_x: 0.0,
            mean_y: 0.0,
            m2_x: 0.0,
            m2_y: 0.0,
            co_moment: 0.0,
        }
    }

    /// Incorporates one finite `(x, y)` pair in `O(1)` time and `0 B` heap.
    pub fn observe(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.count = self.count.saturating_add(1);
        let n = self.count as f64;
        let dx = x - self.mean_x;
        let dy = y - self.mean_y;
        self.mean_x += dx / n;
        self.mean_y += dy / n;
        let dx2 = x - self.mean_x;
        let dy2 = y - self.mean_y;
        self.m2_x += dx * dx2;
        self.m2_y += dy * dy2;
        self.co_moment += dx * dy2;
    }

    /// Merges `other` into `self` via Pébay's parallel formula in `O(1)` time and `0 B` heap.
    pub fn merge(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = *other;
            return;
        }
        let n_a = self.count as f64;
        let n_b = other.count as f64;
        let n = n_a + n_b;
        let dx = other.mean_x - self.mean_x;
        let dy = other.mean_y - self.mean_y;
        self.mean_x += dx * (n_b / n);
        self.mean_y += dy * (n_b / n);
        let factor = (n_a * n_b) / n;
        self.m2_x += other.m2_x + dx * dx * factor;
        self.m2_y += other.m2_y + dy * dy * factor;
        self.co_moment += other.co_moment + dx * dy * factor;
        self.count = self.count.saturating_add(other.count);
    }

    #[must_use]
    pub const fn count(&self) -> u64 {
        self.count
    }

    /// Sample covariance `co_moment / (n - 1)` in `O(1)` time.
    #[must_use]
    pub fn covariance(&self) -> Option<f64> {
        if self.count < 2 {
            return None;
        }
        Some(self.co_moment / ((self.count - 1) as f64))
    }

    /// Pearson correlation `r` clamped to `[-1.0, 1.0]` in `O(1)` time.
    #[must_use]
    pub fn pearson_r(&self) -> Option<f64> {
        if self.count < 2 || self.m2_x <= 0.0 || self.m2_y <= 0.0 {
            return None;
        }
        let denom = (self.m2_x * self.m2_y).sqrt();
        if !denom.is_finite() || denom <= 0.0 {
            return None;
        }
        Some((self.co_moment / denom).clamp(-1.0, 1.0))
    }

    /// Ordinary least-squares slope `co_moment / m2_x` in `O(1)` time.
    #[must_use]
    pub fn slope_beta(&self) -> Option<f64> {
        if self.count < 2 || self.m2_x <= 0.0 {
            return None;
        }
        let beta = self.co_moment / self.m2_x;
        beta.is_finite().then_some(beta)
    }

    /// Coefficient of determination `r^2` clamped to `[0.0, 1.0]` in `O(1)` time.
    #[must_use]
    pub fn r_squared(&self) -> Option<f64> {
        self.pearson_r().map(|r| (r * r).clamp(0.0, 1.0))
    }
}

/// Canonical sovereign bivariate attribution pairs tracked inline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionPair {
    LatencyVsPsiMemSome,
    LatencyVsAcumenT2Hits,
    LatencyVsAccelClockMhz,
    TurnTokensVsVsaCycleQ16,
}

impl AttributionPair {
    /// All four canonical attribution pairs in fixed order.
    pub const ALL: [Self; 4] = [
        Self::LatencyVsPsiMemSome,
        Self::LatencyVsAcumenT2Hits,
        Self::LatencyVsAccelClockMhz,
        Self::TurnTokensVsVsaCycleQ16,
    ];

    /// Returns `(x_metric, y_metric)` canonical labels for this pair.
    #[must_use]
    pub const fn metrics(self) -> (&'static str, &'static str) {
        match self {
            Self::LatencyVsPsiMemSome => ("step_latency_ms", "psi_mem_some"),
            Self::LatencyVsAcumenT2Hits => ("step_latency_ms", "acumen.t2_hits"),
            Self::LatencyVsAccelClockMhz => ("step_latency_ms", "accel.clock_mhz"),
            Self::TurnTokensVsVsaCycleQ16 => ("turn_tokens", "acumen.vsa_cycle_q16"),
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::LatencyVsPsiMemSome => 0,
            Self::LatencyVsAcumenT2Hits => 1,
            Self::LatencyVsAccelClockMhz => 2,
            Self::TurnTokensVsVsaCycleQ16 => 3,
        }
    }
}

/// Summary statistics for one tracked bivariate attribution pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttributionFinding {
    pub pair: AttributionPair,
    pub x_metric: String,
    pub y_metric: String,
    pub samples: u64,
    pub pearson_r: Option<f64>,
    pub slope_beta: Option<f64>,
    pub r_squared: Option<f64>,
}

/// Fixed-size inline tracker for all four `AttributionPair`s (`O(1)` time and space).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamingBivariateAttribution {
    pairs: [WelfordCovariance; 4],
}

impl StreamingBivariateAttribution {
    /// Creates an empty tracker in `O(1)` time and `0 B` heap.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pairs: [WelfordCovariance::new(); 4],
        }
    }

    /// Observes `(x, y)` for `pair` in `O(1)` time and `0 B` heap.
    pub fn observe(&mut self, pair: AttributionPair, x: f64, y: f64) {
        self.pairs[pair.index()].observe(x, y);
    }

    /// Merges all four pair accumulators from `other` in `O(1)` time and `0 B` heap.
    pub fn merge(&mut self, other: &Self) {
        for (dst, src) in self.pairs.iter_mut().zip(other.pairs.iter()) {
            dst.merge(src);
        }
    }

    /// Returns the summary for `pair` in `O(1)` time.
    #[must_use]
    pub fn summary(&self, pair: AttributionPair) -> AttributionFinding {
        let acc = &self.pairs[pair.index()];
        let (x_metric, y_metric) = pair.metrics();
        AttributionFinding {
            pair,
            x_metric: x_metric.to_owned(),
            y_metric: y_metric.to_owned(),
            samples: acc.count(),
            pearson_r: acc.pearson_r(),
            slope_beta: acc.slope_beta(),
            r_squared: acc.r_squared(),
        }
    }

    /// Returns summaries for all four `AttributionPair`s in `O(1)` time.
    #[must_use]
    pub fn summaries(&self) -> Vec<AttributionFinding> {
        AttributionPair::ALL
            .iter()
            .map(|&pair| self.summary(pair))
            .collect()
    }
}

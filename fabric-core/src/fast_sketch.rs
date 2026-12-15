//! Fixed-capacity circular-array `FastDDSketch` with `O(1)` worst-case insert and `0 B` heap alloc.

use crate::sketch::DDSketch;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Fixed-capacity `DDSketch` backed by an inline circular array `[u64; N]`.
///
/// Invariant: all slots outside `[head, (head + active_len) % N)` are `0`.
#[derive(Debug, Clone, PartialEq)]
pub struct FastDDSketch<const N: usize = 512> {
    bins: [u64; N],
    base: i32,
    head: usize,
    active_len: usize,
    alpha: f64,
    gamma: f64,
    log_gamma: f64,
    zero_count: u64,
    negative_count: u64,
    collapsed_low: u64,
    collapsed_high: u64,
    count: u64,
    min: f64,
    max: f64,
}

impl<const N: usize> Default for FastDDSketch<N> {
    fn default() -> Self {
        Self::new(0.01)
    }
}

impl<const N: usize> FastDDSketch<N> {
    /// Creates an empty `FastDDSketch` with `alpha` clamped to `[0.001, 0.5]` (`O(N)` time, `0 B` heap).
    #[must_use]
    pub fn new(alpha: f64) -> Self {
        let clamped_alpha = alpha.clamp(0.001, 0.5);
        let gamma = (1.0 + clamped_alpha) / (1.0 - clamped_alpha);
        Self {
            bins: [0u64; N],
            base: 0,
            head: 0,
            active_len: 0,
            alpha: clamped_alpha,
            gamma,
            log_gamma: gamma.ln(),
            zero_count: 0,
            negative_count: 0,
            collapsed_low: 0,
            collapsed_high: 0,
            count: 0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }

    /// Inserts a finite value in `O(1)` worst-case time and `0 B` heap allocation.
    pub fn insert(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.count = self.count.saturating_add(1);
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        if value < 0.0 {
            self.negative_count = self.negative_count.saturating_add(1);
        } else if value == 0.0 {
            self.zero_count = self.zero_count.saturating_add(1);
        } else {
            self.add_bucket(self.bucket_index(value), 1);
        }
    }

    /// Adds `freq` observations to bucket `idx` in `O(1)` worst-case time (zero loops).
    fn add_bucket(&mut self, idx: i32, freq: u64) {
        if freq == 0 || N == 0 {
            return;
        }
        if self.active_len == 0 {
            self.base = idx;
            self.head = 0;
            self.active_len = 1;
            self.bins[0] = freq;
            return;
        }
        let diff = i64::from(idx) - i64::from(self.base);
        if diff >= 0 && (diff as usize) < self.active_len {
            let slot = (self.head + (diff as usize)) % N;
            self.bins[slot] = self.bins[slot].saturating_add(freq);
        } else if diff >= (self.active_len as i64) && (diff as usize) < N {
            let offset = diff as usize;
            self.active_len = offset + 1;
            let slot = (self.head + offset) % N;
            self.bins[slot] = self.bins[slot].saturating_add(freq);
        } else if diff < 0 {
            let shift = (-diff) as usize;
            let slack = N - self.active_len;
            if shift <= slack {
                self.head = (self.head + N - shift) % N;
                self.base = idx;
                self.active_len += shift;
                self.bins[self.head] = self.bins[self.head].saturating_add(freq);
            } else {
                self.head = (self.head + N - slack) % N;
                self.base = self.base.saturating_sub(slack as i32);
                self.active_len = N;
                self.bins[self.head] = self.bins[self.head].saturating_add(freq);
                self.collapsed_low = self.collapsed_low.saturating_add(freq);
            }
        } else {
            self.active_len = N;
            let tail = (self.head + N - 1) % N;
            self.bins[tail] = self.bins[tail].saturating_add(freq);
            self.collapsed_high = self.collapsed_high.saturating_add(freq);
        }
    }

    /// Merges `other` into `self` in `O(N)` time and `0 B` heap allocation.
    pub fn merge(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        self.count = self.count.saturating_add(other.count);
        self.zero_count = self.zero_count.saturating_add(other.zero_count);
        self.negative_count = self.negative_count.saturating_add(other.negative_count);
        self.collapsed_low = self.collapsed_low.saturating_add(other.collapsed_low);
        self.collapsed_high = self.collapsed_high.saturating_add(other.collapsed_high);
        if other.min < self.min {
            self.min = other.min;
        }
        if other.max > self.max {
            self.max = other.max;
        }
        let same_alpha = (self.alpha - other.alpha).abs() <= f64::EPSILON;
        for offset in 0..other.active_len {
            let freq = other.bins[(other.head + offset) % N];
            if freq == 0 {
                continue;
            }
            let idx = other.base.saturating_add(offset as i32);
            if same_alpha {
                self.add_bucket(idx, freq);
            } else {
                let target_idx = self.bucket_index(other.bucket_value(idx));
                self.add_bucket(target_idx, freq);
            }
        }
    }

    /// Estimates quantile `q` in `[0.0, 1.0]` in `O(N)` time and `0 B` heap allocation.
    #[must_use]
    pub fn quantile(&self, q: f64) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        let q = q.clamp(0.0, 1.0);
        if q == 0.0 {
            return Some(self.min);
        }
        if q == 1.0 {
            return Some(self.max);
        }
        let rank = ((q * (self.count as f64)).ceil() as u64).max(1);
        let non_positive = self.negative_count.saturating_add(self.zero_count);
        if rank <= non_positive {
            return Some(if rank <= self.negative_count {
                self.min
            } else {
                0.0_f64.clamp(self.min, self.max)
            });
        }
        let mut cumulative = non_positive;
        for offset in 0..self.active_len {
            let freq = self.bins[(self.head + offset) % N];
            if freq == 0 {
                continue;
            }
            cumulative = cumulative.saturating_add(freq);
            if cumulative >= rank {
                let idx = self.base.saturating_add(offset as i32);
                return Some(self.bucket_value(idx).clamp(self.min.max(0.0), self.max));
            }
        }
        Some(self.max)
    }

    /// Resets all counters and active bins in `O(N)` time and `0 B` heap allocation.
    pub fn reset(&mut self) {
        self.bins.fill(0);
        self.base = 0;
        self.head = 0;
        self.active_len = 0;
        self.zero_count = 0;
        self.negative_count = 0;
        self.collapsed_low = 0;
        self.collapsed_high = 0;
        self.count = 0;
        self.min = f64::INFINITY;
        self.max = f64::NEG_INFINITY;
    }

    /// Converts this fast sketch into a heap-backed `DDSketch` in `O(N log N)` time.
    #[must_use]
    pub fn to_ddsketch(&self) -> DDSketch {
        let mut out = DDSketch::new(self.alpha, N.max(8));
        if self.count == 0 {
            return out;
        }
        let buckets = (0..self.active_len)
            .filter_map(|offset| {
                let freq = self.bins[(self.head + offset) % N];
                (freq > 0).then_some((self.base.saturating_add(offset as i32), freq))
            })
            .collect();
        out.populate_from_fast_parts(
            self.zero_count,
            self.negative_count,
            self.count,
            self.min,
            self.max,
            buckets,
        );
        out
    }

    pub const fn count(&self) -> u64 {
        self.count
    }
    pub const fn bin_len(&self) -> usize {
        self.active_len
    }
    pub const fn max_bins(&self) -> usize {
        N
    }
    pub const fn alpha(&self) -> f64 {
        self.alpha
    }
    pub fn min(&self) -> Option<f64> {
        (self.count > 0).then_some(self.min)
    }
    pub fn max(&self) -> Option<f64> {
        (self.count > 0).then_some(self.max)
    }
    pub const fn collapsed_low_count(&self) -> u64 {
        self.collapsed_low
    }
    pub const fn collapsed_high_count(&self) -> u64 {
        self.collapsed_high
    }

    fn bucket_index(&self, value: f64) -> i32 {
        (value.max(1e-12).ln() / self.log_gamma).ceil() as i32
    }

    fn bucket_value(&self, idx: i32) -> f64 {
        2.0 * self.gamma.powi(idx) / (1.0 + self.gamma)
    }
}

type FastWire = (
    f64,
    i32,
    u64,
    u64,
    u64,
    u64,
    u64,
    Option<f64>,
    Option<f64>,
    Vec<u64>,
);

impl<const N: usize> Serialize for FastDDSketch<N> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let bins: Vec<u64> = (0..self.active_len)
            .map(|offset| self.bins[(self.head + offset) % N])
            .collect();
        let (min, max) = (
            (self.count > 0).then_some(self.min),
            (self.count > 0).then_some(self.max),
        );
        (
            self.alpha,
            self.base,
            self.zero_count,
            self.negative_count,
            self.collapsed_low,
            self.collapsed_high,
            self.count,
            min,
            max,
            bins,
        )
            .serialize(serializer)
    }
}

impl<'de, const N: usize> Deserialize<'de> for FastDDSketch<N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (alpha, base, zero, neg, c_low, c_high, count, min, max, bins) =
            FastWire::deserialize(deserializer)?;
        let mut sketch = Self::new(alpha);
        sketch.base = base;
        sketch.zero_count = zero;
        sketch.negative_count = neg;
        sketch.collapsed_low = c_low;
        sketch.collapsed_high = c_high;
        sketch.count = count;
        if count > 0 {
            sketch.min = min.unwrap_or(f64::INFINITY);
            sketch.max = max.unwrap_or(f64::NEG_INFINITY);
        }
        for (offset, freq) in bins.into_iter().enumerate().filter(|&(_, f)| f > 0) {
            sketch.add_bucket(base.saturating_add(offset as i32), freq);
        }
        Ok(sketch)
    }
}

//! Rates from monotonic counters.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Recent readings of one counter.
#[derive(Debug)]
pub struct Counter {
    span: Duration,
    points: VecDeque<(Instant, u64)>,
}

impl Counter {
    /// Keeps readings for `span`, which is also the averaging window.
    pub const fn new(span: Duration) -> Self {
        Self {
            span,
            points: VecDeque::new(),
        }
    }

    /// Adds a reading. A counter that went backwards was reset, so it restarts.
    pub fn push(&mut self, at: Instant, value: u64) {
        if self.points.back().is_some_and(|(_, last)| value < *last) {
            self.points.clear();
        }
        self.points.push_back((at, value));
        while self.points.len() > 2 && at.duration_since(self.points[1].0) >= self.span {
            self.points.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// Per-second rate between the last two readings.
    pub fn rate(&self) -> Option<u64> {
        let from = self.points.len().checked_sub(2)?;
        per_second(self.points[from], *self.points.back()?).map(|(rate, _)| rate)
    }

    /// Mean per-second rate over the window, and the seconds it covers.
    pub fn mean(&self) -> Option<(u64, u32)> {
        per_second(*self.points.front()?, *self.points.back()?)
    }

    /// Growth per minute over the window, which keeps slow counters above zero.
    pub fn per_minute(&self) -> Option<u64> {
        let (from, to) = (*self.points.front()?, *self.points.back()?);
        let scaled = (to.0, from.1 + (to.1 - from.1).saturating_mul(60));
        per_second(from, scaled).map(|(rate, _)| rate)
    }
}

fn per_second(from: (Instant, u64), to: (Instant, u64)) -> Option<(u64, u32)> {
    let ms = to.0.duration_since(from.0).as_millis();
    if ms == 0 {
        return None;
    }
    let rate = u128::from(to.1 - from.1) * 1_000 / ms;
    let seconds = u32::try_from((ms + 500) / 1_000).unwrap_or(u32::MAX);
    Some((u64::try_from(rate).unwrap_or(u64::MAX), seconds.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_averages_over_its_window_and_restarts_after_a_reset() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut counter = Counter::new(Duration::from_secs(60));
        counter.push(at(0), 1_000);
        assert_eq!((counter.rate(), counter.mean()), (None, None));
        for s in 1..=100 {
            counter.push(at(s), 1_000 + s * 50);
        }
        assert_eq!(counter.rate(), Some(50));
        assert_eq!(counter.mean(), Some((50, 60)));
        counter.push(at(101), 10);
        assert_eq!(counter.rate(), None);
    }
}

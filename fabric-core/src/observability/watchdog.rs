#![forbid(unsafe_code)]
//! Invariant 6: Out-of-Band Liveness Watchdog evaluator.
//!
//! Expects a `60s` heartbeat from the primary O11y pipeline and triggers an
//! out-of-band page within `180s` of silence, independent of the primary
//! alerting engine.

use serde::{Deserialize, Serialize};

/// Expected heartbeat cadence from the primary O11y pipeline (`60s`).
pub const WATCHDOG_HEARTBEAT_INTERVAL_S: i64 = 60;

/// Maximum tolerated silence before triggering an out-of-band page (`180s`).
pub const WATCHDOG_PAGE_TIMEOUT_S: i64 = 180;

/// Liveness state of the primary observability pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchdogState {
    Healthy,
    Degraded,
    OutOfBandPage,
}

/// Deterministic evaluation outcome emitted by [`WatchdogEvaluator`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchdogStatus {
    pub state: WatchdogState,
    pub silence_s: i64,
    pub ingest_drop_bps: u32,
    pub should_page: bool,
    pub reason: String,
}

/// Pure Sans-I/O out-of-band watchdog liveness evaluator (`O(1)` time and space).
pub struct WatchdogEvaluator;

impl WatchdogEvaluator {
    /// Evaluates heartbeat freshness and ingest drop ratio (`O(1)` time and space).
    #[must_use]
    pub fn evaluate(
        last_heartbeat_s: Option<i64>,
        now_s: i64,
        ingest_drop_bps: u32,
    ) -> WatchdogStatus {
        let Some(last_s) = last_heartbeat_s else {
            return WatchdogStatus {
                state: WatchdogState::OutOfBandPage,
                silence_s: WATCHDOG_PAGE_TIMEOUT_S,
                ingest_drop_bps,
                should_page: true,
                reason: "no heartbeat recorded; out-of-band page triggered".to_string(),
            };
        };

        let silence_s = now_s.saturating_sub(last_s).max(0);
        if silence_s >= WATCHDOG_PAGE_TIMEOUT_S {
            WatchdogStatus {
                state: WatchdogState::OutOfBandPage,
                silence_s,
                ingest_drop_bps,
                should_page: true,
                reason: format!(
                    "primary O11y pipeline silent for {silence_s}s (>= {WATCHDOG_PAGE_TIMEOUT_S}s); out-of-band page triggered"
                ),
            }
        } else if silence_s > WATCHDOG_HEARTBEAT_INTERVAL_S || ingest_drop_bps >= 500 {
            WatchdogStatus {
                state: WatchdogState::Degraded,
                silence_s,
                ingest_drop_bps,
                should_page: false,
                reason: format!(
                    "pipeline degraded: silence={silence_s}s (interval {WATCHDOG_HEARTBEAT_INTERVAL_S}s), ingest_drop={ingest_drop_bps} bps"
                ),
            }
        } else {
            WatchdogStatus {
                state: WatchdogState::Healthy,
                silence_s,
                ingest_drop_bps,
                should_page: false,
                reason: format!(
                    "healthy: heartbeat age {silence_s}s <= {WATCHDOG_HEARTBEAT_INTERVAL_S}s"
                ),
            }
        }
    }
}

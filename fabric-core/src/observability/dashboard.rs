#![forbid(unsafe_code)]
//! Dashboard-as-Code schema validation (Invariants 1, 2, 3, and 4).

use super::{Aggregation, ObservabilityError, Perspective, SignalKind, Tier};
use serde::{Deserialize, Serialize};

pub const MAX_TIER0_PANELS: usize = 15;
pub const MAX_PANEL_TITLE_LEN: usize = 48;
pub const MIN_TIME_REFRESH_S: u32 = 5;
pub const MAX_TIME_REFRESH_S: u32 = 300;

/// One panel in a Dashboard-as-Code specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelSpec {
    pub id: String,
    pub title: String,
    pub perspective: Perspective,
    pub signal: String,
    pub signal_kind: SignalKind,
    pub aggregation: Aggregation,
    pub exemplar_field: Option<String>,
}

/// Top-level Dashboard-as-Code specification (`v1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardSpec {
    pub id: String,
    pub tier: Tier,
    pub refresh_interval_s: u32,
    pub annotations_enabled: bool,
    pub panels: Vec<PanelSpec>,
}

/// Validates `^t[0-2]-[a-z0-9-]+$` without external regex dependencies (`O(L)`).
#[must_use]
pub fn is_valid_dashboard_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.len() < 4 || b[0] != b't' || !matches!(b[1], b'0'..=b'2') || b[2] != b'-' {
        return false;
    }
    b[3..]
        .iter()
        .all(|&c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// Validates a [`DashboardSpec`] against all Dashboard-as-Code schema rules and
/// Invariants 1–4 (`O(P)` time, `O(1)` auxiliary space).
pub fn validate_dashboard_spec(spec: &DashboardSpec) -> Result<(), ObservabilityError> {
    if !is_valid_dashboard_id(&spec.id) {
        return Err(ObservabilityError::invariant(
            "obs-invalid-dashboard-id",
            format!("dashboard id `{}` must match ^t[0-2]-[a-z0-9-]+$", spec.id),
        ));
    }
    let expected_prefix = format!("t{}-", spec.tier.as_u8());
    if !spec.id.starts_with(&expected_prefix) {
        return Err(ObservabilityError::invariant(
            "obs-tier-id-mismatch",
            format!(
                "dashboard id `{}` does not match tier {}",
                spec.id,
                spec.tier.as_u8()
            ),
        ));
    }
    if !(MIN_TIME_REFRESH_S..=MAX_TIME_REFRESH_S).contains(&spec.refresh_interval_s) {
        return Err(ObservabilityError::invariant(
            "obs-invalid-refresh-interval",
            format!(
                "refresh_interval_s {} must be in {MIN_TIME_REFRESH_S}..={MAX_TIME_REFRESH_S}",
                spec.refresh_interval_s
            ),
        ));
    }
    if !spec.annotations_enabled {
        return Err(ObservabilityError::invariant(
            "obs-annotations-disabled",
            "Invariant 4 violation: annotations_enabled must be true",
        ));
    }
    if spec.panels.is_empty() || spec.panels.len() > MAX_TIER0_PANELS {
        return Err(ObservabilityError::invariant(
            "obs-panel-budget-exceeded",
            format!(
                "Invariant 1 violation: panel count {} must be in 1..={MAX_TIER0_PANELS}",
                spec.panels.len()
            ),
        ));
    }

    for panel in &spec.panels {
        if panel.id.is_empty() {
            return Err(ObservabilityError::invariant(
                "obs-panel-id-empty",
                "panel id must be non-empty",
            ));
        }
        if panel.title.is_empty() || panel.title.chars().count() > MAX_PANEL_TITLE_LEN {
            return Err(ObservabilityError::invariant(
                "obs-panel-title-too-long",
                format!(
                    "panel title `{}` exceeds {MAX_PANEL_TITLE_LEN} chars",
                    panel.title
                ),
            ));
        }
        if panel.signal_kind == SignalKind::LatencyHistogram
            && matches!(spec.tier, Tier::Tier0 | Tier::Tier1)
        {
            if !matches!(
                panel.aggregation,
                Aggregation::P50 | Aggregation::P95 | Aggregation::P99
            ) {
                return Err(ObservabilityError::invariant(
                    "obs-latency-histogram-required",
                    format!(
                        "Invariant 2 violation: latency panel `{}` must use p50/p95/p99 histogram",
                        panel.id
                    ),
                ));
            }
            if panel.exemplar_field.as_deref() != Some("trace_id") {
                return Err(ObservabilityError::invariant(
                    "obs-latency-exemplar-required",
                    format!(
                        "Invariant 2 violation: latency panel `{}` must bind exemplar trace_id",
                        panel.id
                    ),
                ));
            }
        }
        if spec.tier == Tier::Tier0
            && panel.signal_kind == SignalKind::Saturation
            && !matches!(
                panel.aggregation,
                Aggregation::Max | Aggregation::P99 | Aggregation::Heatmap
            )
        {
            return Err(ObservabilityError::invariant(
                "obs-saturation-average-forbidden",
                format!(
                    "Invariant 3 violation: Tier 0 saturation panel `{}` must use max, p99, or heatmap",
                    panel.id
                ),
            ));
        }
    }
    Ok(())
}

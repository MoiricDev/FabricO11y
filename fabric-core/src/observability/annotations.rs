#![forbid(unsafe_code)]
//! Invariant 4: Mandatory Global Change Annotation Bus.
//!
//! Every Tier 0 and Tier 1 time-series panel subscribes to this bus and renders
//! synchronized vertical markers with `artifact_ref` context.

use super::ObservabilityError;
use serde::{Deserialize, Serialize};

/// Maximum character length of a Change Annotation summary.
pub const MAX_ANNOTATION_SUMMARY_LEN: usize = 120;

/// Seven canonical change categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeCategory {
    Deploy,
    Config,
    Iac,
    Flag,
    ModelSwap,
    PromptUpdate,
    Scale,
}

impl ChangeCategory {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Deploy => "deploy",
            Self::Config => "config",
            Self::Iac => "iac",
            Self::Flag => "flag",
            Self::ModelSwap => "model_swap",
            Self::PromptUpdate => "prompt_update",
            Self::Scale => "scale",
        }
    }
}

/// One validated Change Annotation event (`v1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeAnnotation {
    pub event_id: String,
    pub timestamp_utc: String,
    pub timestamp_unix_s: i64,
    pub category: ChangeCategory,
    pub env: String,
    pub service: String,
    pub actor: String,
    pub artifact_ref: String,
    pub summary: String,
}

/// Validates a canonical lowercase UUID-v7 (`xxxxxxxx-xxxx-7xxx-[89ab]xxx-xxxxxxxxxxxx`).
#[must_use]
pub fn is_valid_uuidv7(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (idx, &ch) in b.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !matches!(ch, b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
    }
    b[14] == b'7' && matches!(b[19], b'8' | b'9' | b'a' | b'b')
}

/// Validates strict ISO 8601 UTC format `YYYY-MM-DDTHH:MM:SSZ`.
#[must_use]
pub fn is_valid_iso8601_utc(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20 {
        return false;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return false;
    }
    let digits = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];
    if !digits.iter().all(|&i| b[i].is_ascii_digit()) {
        return false;
    }
    let month = (b[5] - b'0') * 10 + (b[6] - b'0');
    let day = (b[8] - b'0') * 10 + (b[9] - b'0');
    let hour = (b[11] - b'0') * 10 + (b[12] - b'0');
    let min = (b[14] - b'0') * 10 + (b[15] - b'0');
    let sec = (b[17] - b'0') * 10 + (b[18] - b'0');
    (1..=12).contains(&month) && (1..=31).contains(&day) && hour <= 23 && min <= 59 && sec <= 59
}

impl ChangeAnnotation {
    /// Validates all schema and invariant constraints on this annotation (`O(L)` time).
    pub fn validate(&self) -> Result<(), ObservabilityError> {
        if !is_valid_uuidv7(&self.event_id) {
            return Err(ObservabilityError::invariant(
                "obs-invalid-uuidv7",
                format!(
                    "event_id `{}` is not a valid lowercase UUID-v7",
                    self.event_id
                ),
            ));
        }
        if !is_valid_iso8601_utc(&self.timestamp_utc) {
            return Err(ObservabilityError::invariant(
                "obs-invalid-utc-timestamp",
                format!(
                    "timestamp_utc `{}` must match YYYY-MM-DDTHH:MM:SSZ",
                    self.timestamp_utc
                ),
            ));
        }
        if self.env.is_empty()
            || self.service.is_empty()
            || self.actor.is_empty()
            || self.artifact_ref.is_empty()
        {
            return Err(ObservabilityError::invariant(
                "obs-annotation-field-empty",
                "env, service, actor, and artifact_ref must be non-empty",
            ));
        }
        if self.summary.is_empty() || self.summary.chars().count() > MAX_ANNOTATION_SUMMARY_LEN {
            return Err(ObservabilityError::invariant(
                "obs-annotation-summary-too-long",
                format!("summary must be 1..={MAX_ANNOTATION_SUMMARY_LEN} chars"),
            ));
        }
        Ok(())
    }
}

/// Ordered in-memory Change Annotation Bus subscribed by Tier 0 and Tier 1 panels.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChangeAnnotationBus {
    events: Vec<ChangeAnnotation>,
}

impl ChangeAnnotationBus {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Validates and appends a Change Annotation in timestamp order (`O(N)` worst case).
    pub fn publish(&mut self, ann: ChangeAnnotation) -> Result<(), ObservabilityError> {
        ann.validate()?;
        self.events.push(ann);
        self.events.sort_by_key(|e| e.timestamp_unix_s);
        Ok(())
    }

    /// Queries synchronized annotations in `[from_s, to_s]` matching optional `env` and `service` filters (`O(N)`).
    #[must_use]
    pub fn query(
        &self,
        from_s: i64,
        to_s: i64,
        env_filter: Option<&str>,
        service_filter: Option<&str>,
    ) -> Vec<&ChangeAnnotation> {
        self.events
            .iter()
            .filter(|e| {
                e.timestamp_unix_s >= from_s
                    && e.timestamp_unix_s <= to_s
                    && env_filter.is_none_or(|env| e.env == env)
                    && service_filter.is_none_or(|svc| e.service == svc)
            })
            .collect()
    }

    #[must_use]
    pub fn all(&self) -> &[ChangeAnnotation] {
        &self.events
    }
}

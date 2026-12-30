//! Typed row decoding, Arrow RecordBatch conversion, cursors, and aggregation helpers.

use crate::{Result, projection_fs::err};
use arrow::{
    array::{ArrayRef, StringArray, UInt64Array},
    datatypes::{DataType, Field, Schema},
    record_batch::RecordBatch,
};
use fabric::{
    canonical::CanonicalRow,
    observation::{self, Data, Outcome},
    private_fs,
    query::*,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering as CmpOrdering,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "k", content = "v", rename_all = "snake_case")]
pub(crate) enum CursorKey {
    CanonicalId(u64),
    Key(String),
    BucketNs(u64),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cursor {
    pub(crate) identity: String,
    pub(crate) snapshot: Snapshot,
    #[serde(default)]
    pub(crate) offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<CursorKey>,
    pub(crate) expires: u64,
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub(crate) fn unhex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return Err("invalid cursor encoding".into());
    }
    s.as_bytes()
        .chunks(2)
        .map(|b| {
            std::str::from_utf8(b)
                .map_err(err)
                .and_then(|s| u8::from_str_radix(s, 16).map_err(err))
        })
        .collect()
}
pub(crate) fn identity(r: &QueryRequest) -> Result<String> {
    let mut r = r.clone();
    r.cursor = None;
    r.query_id.clear();
    Ok(private_fs::sha256_hex(
        &serde_json::to_vec(&r).map_err(err)?,
    ))
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SqlOptStr(pub(crate) Option<String>);

impl Ord for SqlOptStr {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.cmp(b),
            (Some(_), None) => CmpOrdering::Less,
            (None, Some(_)) => CmpOrdering::Greater,
            (None, None) => CmpOrdering::Equal,
        }
    }
}

impl PartialOrd for SqlOptStr {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

#[derive(Default)]
pub(crate) struct StatsAcc {
    pub(crate) count: u64,
    errors: u64,
    pub(crate) cancelled: u64,
    duration_count: u64,
    pub(crate) min_ns: Option<u64>,
    pub(crate) max_ns: Option<u64>,
    sum_ns: u128,
}

impl StatsAcc {
    pub(crate) fn observe(&mut self, status: Option<&str>, duration: Option<u64>) -> Result<()> {
        self.count = self.count.saturating_add(1);
        match status {
            Some("error") => self.errors = self.errors.saturating_add(1),
            Some("cancelled") => self.cancelled = self.cancelled.saturating_add(1),
            _ => {}
        }
        if let Some(dur) = duration {
            self.duration_count = self.duration_count.saturating_add(1);
            self.min_ns = Some(self.min_ns.map_or(dur, |m| m.min(dur)));
            self.max_ns = Some(self.max_ns.map_or(dur, |m| m.max(dur)));
            self.sum_ns = self
                .sum_ns
                .checked_add(u128::from(dur))
                .ok_or("duration sum overflow")?;
        }
        Ok(())
    }

    pub(crate) fn to_json_map(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "count".into(),
            serde_json::Value::String(self.count.to_string()),
        );
        obj.insert(
            "errors".into(),
            serde_json::Value::String(self.errors.to_string()),
        );
        obj.insert(
            "cancelled".into(),
            serde_json::Value::String(self.cancelled.to_string()),
        );
        obj.insert(
            "duration_count".into(),
            serde_json::Value::String(self.duration_count.to_string()),
        );
        obj.insert(
            "min_ns".into(),
            self.min_ns.map_or(serde_json::Value::Null, |v| {
                serde_json::Value::String(v.to_string())
            }),
        );
        obj.insert(
            "max_ns".into(),
            self.max_ns.map_or(serde_json::Value::Null, |v| {
                serde_json::Value::String(v.to_string())
            }),
        );
        if self.duration_count == 0 {
            obj.insert("sum_ns".into(), serde_json::Value::Null);
            obj.insert("mean_ns".into(), serde_json::Value::Null);
        } else {
            let sum = self.sum_ns.to_string();
            let denom = self.duration_count.to_string();
            obj.insert("sum_ns".into(), serde_json::Value::String(sum.clone()));
            obj.insert(
                "mean_ns".into(),
                serde_json::json!({"numerator": sum, "denominator": denom}),
            );
        }
        obj
    }
}

pub(crate) struct EvidenceRow {
    pub(crate) canonical_id: u64,
    pub(crate) origin: String,
    pub(crate) source_id: u64,
    pub(crate) timestamp_ns: u64,
    pub(crate) run_key: Option<String>,
    pub(crate) resource: String,
    pub(crate) raw: String,
}

impl EvidenceRow {
    pub(crate) fn approx_bytes(&self) -> usize {
        128_usize
            .saturating_add(self.origin.len())
            .saturating_add(self.run_key.as_ref().map_or(0, String::len))
            .saturating_add(self.resource.len())
            .saturating_add(self.raw.len())
    }
}

impl PartialEq for EvidenceRow {
    fn eq(&self, other: &Self) -> bool {
        self.canonical_id == other.canonical_id
    }
}

impl Eq for EvidenceRow {}

impl Ord for EvidenceRow {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.canonical_id.cmp(&other.canonical_id)
    }
}

impl PartialOrd for EvidenceRow {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}
pub(crate) struct TypedRow {
    pub(crate) canonical_id: u64,
    pub(crate) origin: String,
    pub(crate) source_id: u64,
    pub(crate) timestamp_ns: u64,
    pub(crate) run: Option<String>,
    pub(crate) resource: String,
    pub(crate) kind: String,
    pub(crate) name: Option<String>,
    duration: Option<u64>,
    pub(crate) status: Option<String>,
    pub(crate) raw: String,
    pub(crate) registry: String,
    pub(crate) gap: Option<String>,
}
impl TypedRow {
    pub(crate) fn decode(row: &CanonicalRow) -> Result<Self> {
        let stored = observation::decode_versioned(row.raw.as_bytes())?;
        let identity = stored.identity();
        let data = stored.data();
        let legacy_run = match data {
            Data::AgentRun { run_id, .. } | Data::ToolExecution { run_id, .. } => {
                Some(run_id.clone())
            }
            _ => None,
        };
        let run = if let Some(context) = stored.context() {
            Some(
                RunKey::Global {
                    run_id: context.run_id.clone(),
                }
                .encoded(),
            )
        } else {
            legacy_run.map(|run_id| {
                RunKey::Legacy {
                    origin: row.origin.clone(),
                    producer: identity.producer.clone(),
                    generation: identity.generation.clone(),
                    run_id,
                }
                .encoded()
            })
        };
        let (kind, name, duration, status, gap) = match data {
            Data::ServiceRequest {
                service,
                duration_ns,
                status,
                ..
            } => (
                "service_request",
                Some(service.clone()),
                Some(*duration_ns),
                Some(*status),
                None,
            ),
            Data::AgentRun {
                agent,
                duration_ns,
                status,
                ..
            } => (
                "agent_run",
                Some(agent.clone()),
                Some(*duration_ns),
                Some(*status),
                None,
            ),
            Data::ToolExecution {
                tool,
                duration_ns,
                status,
                ..
            } => (
                "tool_execution",
                Some(tool.clone()),
                Some(*duration_ns),
                Some(*status),
                None,
            ),
            Data::Gap { source, reason } => (
                "gap",
                None,
                None,
                None,
                Some(serde_json::to_string(&(source, reason)).map_err(err)?),
            ),
            Data::Log { .. } => ("log", None, None, None, None),
            Data::JsonLog { .. } => ("json_log", None, None, None, None),
            Data::Event { .. } => ("event", None, None, None, None),
            Data::Metric { .. } => ("metric", None, None, None, None),
        };
        Ok(Self {
            canonical_id: row.canonical_id,
            origin: row.origin.clone(),
            source_id: row.source_id,
            timestamp_ns: stored.timestamp_ns(),
            run,
            resource: stored.resource().into(),
            kind: kind.into(),
            name,
            duration,
            status: status.map(|s| {
                match s {
                    Outcome::Ok => "ok",
                    Outcome::Error => "error",
                    Outcome::Cancelled => "cancelled",
                }
                .into()
            }),
            raw: row.raw.clone(),
            registry: stored.registry().into(),
            gap,
        })
    }
}
pub(crate) fn schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("canonical_id", DataType::UInt64, false),
        Field::new("origin", DataType::Utf8, false),
        Field::new("source_id", DataType::UInt64, false),
        Field::new("timestamp_ns", DataType::UInt64, false),
        Field::new("run_key", DataType::Utf8, true),
        Field::new("resource", DataType::Utf8, false),
        Field::new("kind", DataType::Utf8, false),
        Field::new("name", DataType::Utf8, true),
        Field::new("duration_ns", DataType::UInt64, true),
        Field::new("status", DataType::Utf8, true),
        Field::new("raw", DataType::Utf8, false),
        Field::new("registry", DataType::Utf8, false),
        Field::new("gap", DataType::Utf8, true),
    ]))
}
pub(crate) fn to_batch(rows: &[TypedRow]) -> Result<RecordBatch> {
    let cols: Vec<ArrayRef> = vec![
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.canonical_id),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.origin.as_str()),
        )),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.source_id),
        )),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.timestamp_ns),
        )),
        Arc::new(StringArray::from_iter(
            rows.iter().map(|r| r.run.as_deref()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.resource.as_str()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.kind.as_str()),
        )),
        Arc::new(StringArray::from_iter(
            rows.iter().map(|r| r.name.as_deref()),
        )),
        Arc::new(UInt64Array::from_iter(rows.iter().map(|r| r.duration))),
        Arc::new(StringArray::from_iter(
            rows.iter().map(|r| r.status.as_deref()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.raw.as_str()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.registry.as_str()),
        )),
        Arc::new(StringArray::from_iter(
            rows.iter().map(|r| r.gap.as_deref()),
        )),
    ];
    RecordBatch::try_new(schema(), cols).map_err(err)
}

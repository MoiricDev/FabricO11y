//! Sans-I/O query plan compiler and typed cell/attribute evaluators for `UnifiedQuerySpec`.

use arrow::array::{
    Array, ArrayRef, BooleanArray, Float64Array, Int64Array, LargeStringArray, StringArray,
    StringViewArray, UInt32Array, UInt64Array,
};
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use fabric_core::arrow_schemas::{
    AGENTS_SCHEMA, FS_EVENTS_SCHEMA, LOGS_SCHEMA, METRICS_SCHEMA, TRACES_SCHEMA, UNITS_SCHEMA,
};
use fabric_core::query_spec::{
    QueryDomain, UnifiedQuerySpec, build_unified_sql, validate_attr_key, validate_ident,
};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const MAX_ATTR_JSON_BYTES: usize = 256 * 1024;

/// Comparison operator supported in `--where` predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CompOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
}

/// Typed scalar cell supporting deterministic total ordering and hashing across Arrow types.
#[derive(Debug, Clone)]
pub enum ScalarCell {
    Null,
    Bool(bool),
    Int64(i64),
    UInt32(u32),
    UInt64(u64),
    Float64(f64),
    Utf8(String),
}

impl ScalarCell {
    /// Approximate heap bytes owned by this cell beyond its inline enum size.
    #[must_use]
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Utf8(s) => s.capacity(),
            _ => 0,
        }
    }

    /// Reads cell `row` from an Arrow array.
    pub fn from_array(array: &ArrayRef, row: usize) -> Result<Self, String> {
        if array.is_null(row) {
            return Ok(Self::Null);
        }
        match array.data_type() {
            DataType::Boolean => Ok(Self::Bool(
                array
                    .as_any()
                    .downcast_ref::<BooleanArray>()
                    .ok_or("Boolean downcast failed")?
                    .value(row),
            )),
            DataType::Int64 => Ok(Self::Int64(
                array
                    .as_any()
                    .downcast_ref::<Int64Array>()
                    .ok_or("Int64 downcast failed")?
                    .value(row),
            )),
            DataType::UInt32 => Ok(Self::UInt32(
                array
                    .as_any()
                    .downcast_ref::<UInt32Array>()
                    .ok_or("UInt32 downcast failed")?
                    .value(row),
            )),
            DataType::UInt64 => Ok(Self::UInt64(
                array
                    .as_any()
                    .downcast_ref::<UInt64Array>()
                    .ok_or("UInt64 downcast failed")?
                    .value(row),
            )),
            DataType::Float64 => Ok(Self::Float64(
                array
                    .as_any()
                    .downcast_ref::<Float64Array>()
                    .ok_or("Float64 downcast failed")?
                    .value(row),
            )),
            DataType::Utf8 => Ok(Self::Utf8(
                array
                    .as_any()
                    .downcast_ref::<StringArray>()
                    .ok_or("Utf8 downcast failed")?
                    .value(row)
                    .to_owned(),
            )),
            DataType::LargeUtf8 => Ok(Self::Utf8(
                array
                    .as_any()
                    .downcast_ref::<LargeStringArray>()
                    .ok_or("LargeUtf8 downcast failed")?
                    .value(row)
                    .to_owned(),
            )),
            DataType::Utf8View => Ok(Self::Utf8(
                array
                    .as_any()
                    .downcast_ref::<StringViewArray>()
                    .ok_or("Utf8View downcast failed")?
                    .value(row)
                    .to_owned(),
            )),
            other => Err(format!("unsupported Arrow column type: {other}")),
        }
    }

    fn canonical_f64_bits(v: f64) -> u64 {
        if v.is_nan() {
            f64::NAN.to_bits()
        } else if v == 0.0 {
            0.0_f64.to_bits()
        } else {
            v.to_bits()
        }
    }

    /// Formats non-null scalar values for substring (`~`) matching.
    #[must_use]
    pub fn to_match_string(&self) -> Option<String> {
        match self {
            Self::Null => None,
            Self::Bool(b) => Some(b.to_string()),
            Self::Int64(v) => Some(v.to_string()),
            Self::UInt32(v) => Some(v.to_string()),
            Self::UInt64(v) => Some(v.to_string()),
            Self::Float64(v) => Some(v.to_string()),
            Self::Utf8(s) => Some(s.clone()),
        }
    }
}

impl PartialEq for ScalarCell {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int64(a), Self::Int64(b)) => a == b,
            (Self::UInt32(a), Self::UInt32(b)) => a == b,
            (Self::UInt64(a), Self::UInt64(b)) => a == b,
            (Self::Float64(a), Self::Float64(b)) => {
                Self::canonical_f64_bits(*a) == Self::canonical_f64_bits(*b)
            }
            (Self::Utf8(a), Self::Utf8(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for ScalarCell {}

impl Hash for ScalarCell {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Null => {}
            Self::Bool(b) => b.hash(state),
            Self::Int64(v) => v.hash(state),
            Self::UInt32(v) => v.hash(state),
            Self::UInt64(v) => v.hash(state),
            Self::Float64(v) => Self::canonical_f64_bits(*v).hash(state),
            Self::Utf8(s) => s.hash(state),
        }
    }
}

impl Ord for ScalarCell {
    fn cmp(&self, other: &Self) -> Ordering {
        // SQL NULLS LAST in ascending order.
        match (self, other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Null, _) => Ordering::Greater,
            (_, Self::Null) => Ordering::Less,
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Int64(a), Self::Int64(b)) => a.cmp(b),
            (Self::UInt32(a), Self::UInt32(b)) => a.cmp(b),
            (Self::UInt64(a), Self::UInt64(b)) => a.cmp(b),
            (Self::Float64(a), Self::Float64(b)) => {
                let na = if a.is_nan() {
                    f64::NAN
                } else if *a == 0.0 {
                    0.0
                } else {
                    *a
                };
                let nb = if b.is_nan() {
                    f64::NAN
                } else if *b == 0.0 {
                    0.0
                } else {
                    *b
                };
                na.total_cmp(&nb)
            }
            (Self::Utf8(a), Self::Utf8(b)) => a.cmp(b),
            (a, b) => format!("{a:?}").cmp(&format!("{b:?}")),
        }
    }
}

impl PartialOrd for ScalarCell {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Reads a UTF-8 cell from `StringArray`, `LargeStringArray`, or `StringViewArray`.
#[must_use]
pub fn read_utf8_cell(array: &ArrayRef, row: usize) -> Option<&str> {
    if array.is_null(row) {
        return None;
    }
    if let Some(a) = array.as_any().downcast_ref::<StringArray>() {
        Some(a.value(row))
    } else if let Some(a) = array.as_any().downcast_ref::<LargeStringArray>() {
        Some(a.value(row))
    } else if let Some(a) = array.as_any().downcast_ref::<StringViewArray>() {
        Some(a.value(row))
    } else {
        None
    }
}

fn lookup_json_attr<'a>(root: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if let Some(obj) = root.as_object()
        && let Some(direct) = obj.get(key)
    {
        return Some(direct);
    }
    let mut current = root;
    for segment in key.split('.') {
        current = current.as_object()?.get(segment)?;
    }
    Some(current)
}

fn json_value_as_str(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn json_value_as_f64(val: &serde_json::Value) -> Option<f64> {
    match val {
        serde_json::Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        serde_json::Value::String(s) => s.parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    }
}

/// Evaluates `fabric_attr_str(raw_json, key)` semantics in pure Rust.
#[must_use]
pub fn extract_attr_str(raw_json: Option<&str>, key: &str) -> Option<String> {
    let raw = raw_json?;
    if raw.is_empty() || raw == "{}" || raw.len() > MAX_ATTR_JSON_BYTES || key.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(raw).ok()?;
    let val = lookup_json_attr(&parsed, key)?;
    json_value_as_str(val)
}

/// Evaluates `fabric_attr_num(raw_json, key)` semantics in pure Rust.
#[must_use]
pub fn extract_attr_num(raw_json: Option<&str>, key: &str) -> Option<f64> {
    let raw = raw_json?;
    if raw.is_empty() || raw == "{}" || raw.len() > MAX_ATTR_JSON_BYTES || key.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(raw).ok()?;
    let val = lookup_json_attr(&parsed, key)?;
    json_value_as_f64(val)
}

/// Evaluates `correlation_id` coalesce semantics across `traces`, `logs`, and `metrics`.
#[must_use]
pub fn extract_correlation_id(raw_json: Option<&str>, trace_id: Option<&str>) -> Option<String> {
    if let Some(raw) = raw_json
        && !raw.is_empty()
        && raw != "{}"
        && raw.len() <= MAX_ATTR_JSON_BYTES
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw)
    {
        if let Some(s) = lookup_json_attr(&parsed, "correlation_id").and_then(json_value_as_str) {
            return Some(s);
        }
        if let Some(s) = lookup_json_attr(&parsed, "context_run_id").and_then(json_value_as_str) {
            return Some(s);
        }
    }
    trace_id.map(str::to_owned)
}

#[derive(Debug, Clone)]
pub enum PredTarget {
    Utf8(String),
    Bool(bool),
    Int64(i64),
    UInt32(u32),
    UInt64(u64),
    Float64(f64),
}

#[derive(Debug, Clone)]
pub enum AttrPredTarget {
    Str(String),
    Num(f64),
}

#[derive(Debug, Clone)]
pub enum CompiledPredicate {
    Column {
        col_idx: usize,
        op: CompOp,
        target: PredTarget,
    },
    Attr {
        json_col_idx: usize,
        trace_id_idx: Option<usize>,
        key: String,
        is_correlation: bool,
        op: CompOp,
        target: AttrPredTarget,
    },
}

#[derive(Debug, Clone)]
pub enum GroupExpr {
    Column {
        col_idx: usize,
        name: String,
        data_type: DataType,
        nullable: bool,
    },
    AttrStr {
        json_col_idx: usize,
        trace_id_idx: Option<usize>,
        key: String,
        is_correlation: bool,
        alias: String,
    },
}

#[derive(Debug, Clone)]
pub enum AggTarget {
    Column {
        col_idx: usize,
        data_type: DataType,
    },
    AttrNum {
        json_col_idx: usize,
        key: String,
    },
    AttrStr {
        json_col_idx: usize,
        trace_id_idx: Option<usize>,
        key: String,
        is_correlation: bool,
    },
}

#[derive(Debug, Clone)]
pub enum AggKind {
    CountStar,
    Count(AggTarget),
    Sum(AggTarget),
    Avg(AggTarget),
    Min(AggTarget),
    Max(AggTarget),
    Quantile {
        col_idx: usize,
        data_type: DataType,
        q: f64,
        /// Shared quantile slot index per unique column inside a group state.
        slot: usize,
    },
}

#[derive(Debug, Clone)]
pub struct AggExpr {
    pub kind: AggKind,
    pub alias: String,
    pub out_type: DataType,
    pub nullable: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct OrderKey {
    pub col_idx: usize,
    pub desc: bool,
}

/// Validated, projection-pushed execution plan compiled from `UnifiedQuerySpec`.
#[derive(Debug, Clone)]
pub struct CompiledPlan {
    pub input_schema: SchemaRef,
    pub output_schema: SchemaRef,
    pub predicates: Vec<CompiledPredicate>,
    pub group_by: Vec<GroupExpr>,
    pub aggs: Vec<AggExpr>,
    pub quantile_columns: Vec<(usize, DataType)>,
    pub order_by: Vec<OrderKey>,
    pub limit: usize,
    pub projection: Option<Vec<usize>>,
}

impl CompiledPlan {
    /// Returns the Arrow schema for a telemetry domain.
    #[must_use]
    pub fn domain_schema(domain: QueryDomain) -> SchemaRef {
        match domain {
            QueryDomain::Metrics => METRICS_SCHEMA.clone(),
            QueryDomain::Logs => LOGS_SCHEMA.clone(),
            QueryDomain::Traces => TRACES_SCHEMA.clone(),
            QueryDomain::Units => UNITS_SCHEMA.clone(),
            QueryDomain::Fs => FS_EVENTS_SCHEMA.clone(),
            QueryDomain::Agents => AGENTS_SCHEMA.clone(),
        }
    }

    /// Compiles and validates `UnifiedQuerySpec` into a typed columnar execution plan.
    pub fn compile(
        spec: &UnifiedQuerySpec,
        default_order: Option<&str>,
        requires_full_row_union: bool,
    ) -> Result<Self, String> {
        // Reuse the canonical Sans-I/O validator so every error message stays identical.
        let _ = build_unified_sql(spec, default_order)?;
        let input_schema = Self::domain_schema(spec.domain);
        let mut predicates = Vec::new();
        let mut needed_cols: BTreeSet<usize> = BTreeSet::new();

        if let Some(since_ms) = spec.since_ms
            && matches!(
                spec.domain,
                QueryDomain::Metrics | QueryDomain::Logs | QueryDomain::Traces | QueryDomain::Fs
            )
            && let Ok(ts_idx) = input_schema.index_of("timestamp_ms")
        {
            needed_cols.insert(ts_idx);
            predicates.push(CompiledPredicate::Column {
                col_idx: ts_idx,
                op: CompOp::Ge,
                target: PredTarget::Int64(since_ms),
            });
        }

        for raw in &spec.where_clauses {
            let (col_raw, op, val) = split_raw_predicate(raw)?;
            if let Some(attr) = resolve_attr_info(spec.domain, &input_schema, col_raw)? {
                needed_cols.insert(attr.json_col_idx);
                if let Some(tid) = attr.trace_id_idx {
                    needed_cols.insert(tid);
                }
                let target = compile_attr_target(op, val, attr.is_numeric);
                predicates.push(CompiledPredicate::Attr {
                    json_col_idx: attr.json_col_idx,
                    trace_id_idx: attr.trace_id_idx,
                    key: attr.key,
                    is_correlation: attr.is_correlation,
                    op,
                    target,
                });
            } else {
                validate_ident(col_raw)?;
                let lower = col_raw.to_ascii_lowercase();
                let col_idx = input_schema
                    .index_of(&lower)
                    .map_err(|_| format!("unknown {} field '{}'", spec.domain, col_raw))?;
                let field = input_schema.field(col_idx);
                needed_cols.insert(col_idx);
                let target = compile_column_target(col_raw, op, val, field.data_type())?;
                predicates.push(CompiledPredicate::Column {
                    col_idx,
                    op,
                    target,
                });
            }
        }

        let mut group_by = Vec::new();
        for col_raw in &spec.group_by {
            if let Some(attr) = resolve_attr_info(spec.domain, &input_schema, col_raw)? {
                needed_cols.insert(attr.json_col_idx);
                if let Some(tid) = attr.trace_id_idx {
                    needed_cols.insert(tid);
                }
                group_by.push(GroupExpr::AttrStr {
                    json_col_idx: attr.json_col_idx,
                    trace_id_idx: attr.trace_id_idx,
                    key: attr.key,
                    is_correlation: attr.is_correlation,
                    alias: attr.alias,
                });
            } else {
                validate_ident(col_raw)?;
                let lower = col_raw.to_ascii_lowercase();
                let col_idx = input_schema
                    .index_of(&lower)
                    .map_err(|_| format!("unknown {} field '{}'", spec.domain, col_raw))?;
                let field = input_schema.field(col_idx);
                needed_cols.insert(col_idx);
                group_by.push(GroupExpr::Column {
                    col_idx,
                    name: field.name().clone(),
                    data_type: field.data_type().clone(),
                    nullable: field.is_nullable(),
                });
            }
        }

        let mut aggs = Vec::new();
        let mut quantile_columns: Vec<(usize, DataType)> = Vec::new();
        let is_agg_query = !group_by.is_empty() || !spec.agg_specs.is_empty();
        if is_agg_query {
            if spec.agg_specs.is_empty() {
                aggs.push(AggExpr {
                    kind: AggKind::CountStar,
                    alias: "count".into(),
                    out_type: DataType::Int64,
                    nullable: false,
                });
            } else {
                for raw_agg in &spec.agg_specs {
                    let expr = compile_agg(
                        spec.domain,
                        &input_schema,
                        raw_agg,
                        &mut needed_cols,
                        &mut quantile_columns,
                    )?;
                    aggs.push(expr);
                }
            }
        }

        let output_schema = if is_agg_query {
            let mut fields = Vec::with_capacity(group_by.len() + aggs.len());
            for g in &group_by {
                match g {
                    GroupExpr::Column {
                        name,
                        data_type,
                        nullable,
                        ..
                    } => fields.push(Field::new(name, data_type.clone(), *nullable)),
                    GroupExpr::AttrStr { alias, .. } => {
                        fields.push(Field::new(alias, DataType::Utf8, true));
                    }
                }
            }
            for a in &aggs {
                fields.push(Field::new(&a.alias, a.out_type.clone(), a.nullable));
            }
            Arc::new(Schema::new(fields))
        } else {
            Arc::clone(&input_schema)
        };

        let mut order_by = Vec::new();
        if !is_agg_query && let Some(order_spec) = default_order {
            for part in order_spec.split(',') {
                let mut tokens = part.split_whitespace();
                let Some(col_name) = tokens.next() else {
                    continue;
                };
                let desc = tokens
                    .next()
                    .is_some_and(|dir| dir.eq_ignore_ascii_case("DESC"));
                if let Ok(col_idx) = input_schema.index_of(&col_name.to_ascii_lowercase()) {
                    order_by.push(OrderKey { col_idx, desc });
                }
            }
        }

        let projection = if requires_full_row_union || !is_agg_query {
            None
        } else {
            Some(needed_cols.into_iter().collect())
        };

        Ok(Self {
            input_schema,
            output_schema,
            predicates,
            group_by,
            aggs,
            quantile_columns,
            order_by,
            limit: spec.limit.clamp(1, 5000),
            projection,
        })
    }

    #[must_use]
    pub fn is_aggregate(&self) -> bool {
        !self.group_by.is_empty() || !self.aggs.is_empty()
    }
}

struct AttrInfo {
    json_col_idx: usize,
    trace_id_idx: Option<usize>,
    key: String,
    alias: String,
    is_correlation: bool,
    is_numeric: bool,
}

fn resolve_attr_info(
    domain: QueryDomain,
    schema: &Schema,
    raw: &str,
) -> Result<Option<AttrInfo>, String> {
    if validate_ident(raw).is_ok() && raw != "correlation_id" {
        return Ok(None);
    }
    if raw != "correlation_id" && !raw.starts_with("attr.") && !raw.contains('.') {
        validate_ident(raw)?;
    }
    let key = raw.strip_prefix("attr.").unwrap_or(raw);
    validate_attr_key(key)?;
    let json_col_name = match domain {
        QueryDomain::Metrics => "labels_json",
        QueryDomain::Logs | QueryDomain::Traces => "attributes_json",
        QueryDomain::Units | QueryDomain::Fs | QueryDomain::Agents => {
            return Err(format!(
                "domain '{domain}' has no JSON attribute column for '{raw}'"
            ));
        }
    };
    let json_col_idx = schema
        .index_of(json_col_name)
        .map_err(|_| format!("missing JSON column '{json_col_name}' in {domain}"))?;
    let is_correlation = key == "correlation_id";
    let trace_id_idx = if is_correlation && domain == QueryDomain::Traces {
        schema.index_of("trace_id").ok()
    } else {
        None
    };
    let alias = key.replace(['.', '-'], "_");
    validate_ident(&alias)?;
    Ok(Some(AttrInfo {
        json_col_idx,
        trace_id_idx,
        key: key.to_owned(),
        alias,
        is_correlation,
        is_numeric: fabric_core::conventions::NUMERIC.contains(&key),
    }))
}

fn split_raw_predicate(raw: &str) -> Result<(&str, CompOp, &str), String> {
    let trimmed = raw.trim();
    let best = [
        ("!=", CompOp::Ne),
        (">=", CompOp::Ge),
        ("<=", CompOp::Le),
        ("=", CompOp::Eq),
        (">", CompOp::Gt),
        ("<", CompOp::Lt),
        ("~", CompOp::Contains),
    ]
    .into_iter()
    .filter_map(|(tok, op)| {
        trimmed
            .find(tok)
            .map(|pos| (pos, std::cmp::Reverse(tok.len()), tok.len(), op))
    })
    .min();
    let Some((pos, _, len, op)) = best else {
        return Err(format!(
            "invalid --where clause '{raw}' (expected col=val, col!=val, col>num, or col~substr)"
        ));
    };
    Ok((trimmed[..pos].trim(), op, trimmed[pos + len..].trim()))
}

fn compile_attr_target(op: CompOp, value: &str, default_numeric: bool) -> AttrPredTarget {
    if op == CompOp::Contains {
        return AttrPredTarget::Str(value.to_owned());
    }
    let allow_numeric = matches!(op, CompOp::Gt | CompOp::Ge | CompOp::Lt | CompOp::Le)
        || (matches!(op, CompOp::Eq | CompOp::Ne) && default_numeric);
    if allow_numeric {
        if let Ok(iv) = value.parse::<i64>() {
            return AttrPredTarget::Num(iv as f64);
        }
        if let Ok(fv) = value.parse::<f64>()
            && fv.is_finite()
        {
            return AttrPredTarget::Num(if fv == 0.0 { 0.0 } else { fv });
        }
    }
    AttrPredTarget::Str(value.to_owned())
}

fn compile_column_target(
    column: &str,
    op: CompOp,
    value: &str,
    data_type: &DataType,
) -> Result<PredTarget, String> {
    if op == CompOp::Contains {
        return Ok(PredTarget::Utf8(value.to_owned()));
    }
    match data_type {
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => {
            Ok(PredTarget::Utf8(value.to_owned()))
        }
        DataType::Boolean if matches!(op, CompOp::Eq | CompOp::Ne) => value
            .to_ascii_lowercase()
            .parse::<bool>()
            .map(PredTarget::Bool)
            .map_err(|_| format!("invalid Boolean value '{value}' for field '{column}'")),
        DataType::Boolean => Err(format!("operator is invalid for Boolean field '{column}'")),
        DataType::Int64 => value
            .parse::<i64>()
            .map(PredTarget::Int64)
            .map_err(|_| format!("invalid Int64 value '{value}' for field '{column}'")),
        DataType::UInt32 => value
            .parse::<u32>()
            .map(PredTarget::UInt32)
            .map_err(|_| format!("invalid UInt32 value '{value}' for field '{column}'")),
        DataType::UInt64 => value
            .parse::<u64>()
            .map(PredTarget::UInt64)
            .map_err(|_| format!("invalid UInt64 value '{value}' for field '{column}'")),
        DataType::Float64 => value
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| PredTarget::Float64(if v == 0.0 { 0.0 } else { v }))
            .ok_or_else(|| format!("invalid Float64 value '{value}' for field '{column}'")),
        other => Err(format!("field '{column}' has unsupported type {other}")),
    }
}

fn compile_agg(
    domain: QueryDomain,
    schema: &Schema,
    raw: &str,
    needed_cols: &mut BTreeSet<usize>,
    quantile_columns: &mut Vec<(usize, DataType)>,
) -> Result<AggExpr, String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("count") || trimmed.eq_ignore_ascii_case("count(*)") {
        return Ok(AggExpr {
            kind: AggKind::CountStar,
            alias: "count".into(),
            out_type: DataType::Int64,
            nullable: false,
        });
    }
    let (func_raw, col_raw) = trimmed
        .strip_suffix(')')
        .and_then(|s| s.split_once('('))
        .or_else(|| trimmed.split_once(':'))
        .ok_or_else(|| format!("invalid --agg spec '{raw}'"))?;
    let func = func_raw.trim().to_ascii_lowercase();
    let col = col_raw.trim();

    if let Some(attr) = resolve_attr_info(domain, schema, col)? {
        needed_cols.insert(attr.json_col_idx);
        if let Some(tid) = attr.trace_id_idx {
            needed_cols.insert(tid);
        }
        let num_target = AggTarget::AttrNum {
            json_col_idx: attr.json_col_idx,
            key: attr.key.clone(),
        };
        let str_target = AggTarget::AttrStr {
            json_col_idx: attr.json_col_idx,
            trace_id_idx: attr.trace_id_idx,
            key: attr.key,
            is_correlation: attr.is_correlation,
        };
        return match func.as_str() {
            "sum" => Ok(AggExpr {
                kind: AggKind::Sum(num_target),
                alias: format!("sum_{}", attr.alias),
                out_type: DataType::Float64,
                nullable: true,
            }),
            "avg" => Ok(AggExpr {
                kind: AggKind::Avg(num_target),
                alias: format!("avg_{}", attr.alias),
                out_type: DataType::Float64,
                nullable: true,
            }),
            "min" => Ok(AggExpr {
                kind: AggKind::Min(num_target),
                alias: format!("min_{}", attr.alias),
                out_type: DataType::Float64,
                nullable: true,
            }),
            "max" => Ok(AggExpr {
                kind: AggKind::Max(num_target),
                alias: format!("max_{}", attr.alias),
                out_type: DataType::Float64,
                nullable: true,
            }),
            "count" => Ok(AggExpr {
                kind: AggKind::Count(str_target),
                alias: format!("count_{}", attr.alias),
                out_type: DataType::Int64,
                nullable: false,
            }),
            "p50" | "p90" | "p95" | "p99" => Err(format!(
                "percentile requires a numeric {domain} field, but '{col}' is a JSON attribute"
            )),
            other => Err(format!("unsupported aggregate '{other}'")),
        };
    }

    validate_ident(col)?;
    let lower = col.to_ascii_lowercase();
    let col_idx = schema
        .index_of(&lower)
        .map_err(|_| format!("unknown {domain} field '{col}'"))?;
    let dt = schema.field(col_idx).data_type().clone();
    needed_cols.insert(col_idx);
    let target = AggTarget::Column {
        col_idx,
        data_type: dt.clone(),
    };
    let alias_col = col.to_ascii_lowercase();

    match func.as_str() {
        "count" => Ok(AggExpr {
            kind: AggKind::Count(target),
            alias: format!("count_{alias_col}"),
            out_type: DataType::Int64,
            nullable: false,
        }),
        "sum" => {
            let out_type = match dt {
                DataType::Int64 => DataType::Int64,
                DataType::UInt32 | DataType::UInt64 => DataType::UInt64,
                DataType::Float64 => DataType::Float64,
                other => return Err(format!("SUM unsupported for type {other}")),
            };
            Ok(AggExpr {
                kind: AggKind::Sum(target),
                alias: format!("sum_{alias_col}"),
                out_type,
                nullable: true,
            })
        }
        "avg" => Ok(AggExpr {
            kind: AggKind::Avg(target),
            alias: format!("avg_{alias_col}"),
            out_type: DataType::Float64,
            nullable: true,
        }),
        "min" => Ok(AggExpr {
            kind: AggKind::Min(target),
            alias: format!("min_{alias_col}"),
            out_type: dt,
            nullable: true,
        }),
        "max" => Ok(AggExpr {
            kind: AggKind::Max(target),
            alias: format!("max_{alias_col}"),
            out_type: dt,
            nullable: true,
        }),
        "p50" | "p90" | "p95" | "p99" => {
            if !matches!(
                dt,
                DataType::Float64 | DataType::Int64 | DataType::UInt32 | DataType::UInt64
            ) {
                return Err(format!(
                    "percentile requires a numeric {domain} field, but '{col}' has type {dt}"
                ));
            }
            let q = match func.as_str() {
                "p50" => 0.50,
                "p90" => 0.90,
                "p95" => 0.95,
                "p99" => 0.99,
                _ => unreachable!(),
            };
            let slot = match quantile_columns.iter().position(|(c, _)| *c == col_idx) {
                Some(idx) => idx,
                None => {
                    let idx = quantile_columns.len();
                    quantile_columns.push((col_idx, dt.clone()));
                    idx
                }
            };
            Ok(AggExpr {
                kind: AggKind::Quantile {
                    col_idx,
                    data_type: dt,
                    q,
                    slot,
                },
                alias: format!("{func}_{alias_col}"),
                out_type: DataType::Float64,
                nullable: true,
            })
        }
        other => Err(format!("unsupported aggregate '{other}'")),
    }
}

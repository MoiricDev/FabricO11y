//! Sans-I/O query domain parsing and safe SQL compilation (Arrow-free).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Pure domain column data type for schema-validated query compilation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColumnType {
    Utf8,
    Boolean,
    Int64,
    UInt32,
    UInt64,
    Float64,
}

impl fmt::Display for ColumnType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Utf8 => "Utf8",
            Self::Boolean => "Boolean",
            Self::Int64 => "Int64",
            Self::UInt32 => "UInt32",
            Self::UInt64 => "UInt64",
            Self::Float64 => "Float64",
        };
        f.write_str(name)
    }
}

const METRICS_FIELDS: &[(&str, ColumnType)] = &[
    ("timestamp_ms", ColumnType::Int64),
    ("name", ColumnType::Utf8),
    ("value", ColumnType::Float64),
    ("host", ColumnType::Utf8),
    ("slice", ColumnType::Utf8),
    ("unit", ColumnType::Utf8),
    ("pid", ColumnType::UInt32),
    ("labels_json", ColumnType::Utf8),
];

const LOGS_FIELDS: &[(&str, ColumnType)] = &[
    ("timestamp_ms", ColumnType::Int64),
    ("level", ColumnType::Utf8),
    ("source", ColumnType::Utf8),
    ("unit", ColumnType::Utf8),
    ("message", ColumnType::Utf8),
    ("attributes_json", ColumnType::Utf8),
];

const TRACES_FIELDS: &[(&str, ColumnType)] = &[
    ("timestamp_ms", ColumnType::Int64),
    ("trace_id", ColumnType::Utf8),
    ("span_id", ColumnType::Utf8),
    ("parent_span_id", ColumnType::Utf8),
    ("name", ColumnType::Utf8),
    ("service", ColumnType::Utf8),
    ("duration_ms", ColumnType::Float64),
    ("status", ColumnType::Utf8),
    ("attributes_json", ColumnType::Utf8),
];

const UNITS_FIELDS: &[(&str, ColumnType)] = &[
    ("name", ColumnType::Utf8),
    ("manager", ColumnType::Utf8),
    ("slice", ColumnType::Utf8),
    ("active_state", ColumnType::Utf8),
    ("sub_state", ColumnType::Utf8),
    ("transient", ColumnType::Boolean),
    ("collect_mode_enabled", ColumnType::Boolean),
    ("orphaned_reason", ColumnType::Utf8),
    ("main_pid", ColumnType::UInt32),
    ("memory_current_bytes", ColumnType::UInt64),
    ("cpu_usage_usec", ColumnType::UInt64),
    ("populated", ColumnType::Boolean),
];

const FS_EVENTS_FIELDS: &[(&str, ColumnType)] = &[
    ("timestamp_ms", ColumnType::Int64),
    ("path", ColumnType::Utf8),
    ("mount_point", ColumnType::Utf8),
    ("event_kind", ColumnType::Utf8),
    ("size_bytes", ColumnType::UInt64),
    ("delta_bytes", ColumnType::Int64),
    ("owner_pid", ColumnType::UInt32),
    ("owner_unit", ColumnType::Utf8),
    ("owner_slice", ColumnType::Utf8),
];

const AGENTS_FIELDS: &[(&str, ColumnType)] = &[
    ("session_id", ColumnType::Utf8),
    ("agent_name", ColumnType::Utf8),
    ("slice", ColumnType::Utf8),
    ("unit", ColumnType::Utf8),
    ("pid_count", ColumnType::UInt64),
    ("rss_bytes", ColumnType::UInt64),
    ("write_bytes", ColumnType::UInt64),
    ("touched_paths", ColumnType::Utf8),
];

/// Telemetry domain selectable via `fabric query <domain>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryDomain {
    Metrics,
    Logs,
    Traces,
    Units,
    Fs,
    Agents,
}

impl QueryDomain {
    /// Returns the ordered `(column_name, ColumnType)` table for this domain (`O(1)`).
    #[must_use]
    pub const fn fields(self) -> &'static [(&'static str, ColumnType)] {
        match self {
            Self::Metrics => METRICS_FIELDS,
            Self::Logs => LOGS_FIELDS,
            Self::Traces => TRACES_FIELDS,
            Self::Units => UNITS_FIELDS,
            Self::Fs => FS_EVENTS_FIELDS,
            Self::Agents => AGENTS_FIELDS,
        }
    }

    /// Looks up a column's pure [`ColumnType`] by lowercase column name (`O(C)` where `C <= 12`).
    #[must_use]
    pub fn field_type(self, name: &str) -> Option<ColumnType> {
        self.fields()
            .iter()
            .find_map(|&(col, ty)| (col == name).then_some(ty))
    }
}

impl fmt::Display for QueryDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Metrics => "metrics",
            Self::Logs => "logs",
            Self::Traces => "traces",
            Self::Units => "units",
            Self::Fs => "fs",
            Self::Agents => "agents",
        };
        f.write_str(s)
    }
}

impl FromStr for QueryDomain {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "metrics" | "metric" => Ok(Self::Metrics),
            "logs" | "log" => Ok(Self::Logs),
            "traces" | "trace" => Ok(Self::Traces),
            "units" | "unit" => Ok(Self::Units),
            "fs" | "fs_events" | "filesystem" => Ok(Self::Fs),
            "agents" | "agent" => Ok(Self::Agents),
            other => Err(format!(
                "unknown query domain '{other}' (expected metrics, logs, traces, units, fs, or agents)"
            )),
        }
    }
}

/// Parses human durations (`30s`, `5m`, `1h`, `7d`, `500ms`) into milliseconds.
pub fn parse_duration_ms(raw: &str) -> Result<i64, String> {
    let trimmed = raw.trim();
    if let Some(num) = trimmed.strip_suffix("ms") {
        let v: i64 = num
            .parse()
            .map_err(|_| format!("invalid duration: {raw}"))?;
        return Ok(v.max(0));
    }
    if let Some(num) = trimmed.strip_suffix('s') {
        let v: i64 = num
            .parse()
            .map_err(|_| format!("invalid duration: {raw}"))?;
        return Ok(v.saturating_mul(1000).max(0));
    }
    if let Some(num) = trimmed.strip_suffix('m') {
        let v: i64 = num
            .parse()
            .map_err(|_| format!("invalid duration: {raw}"))?;
        return Ok(v.saturating_mul(60_000).max(0));
    }
    if let Some(num) = trimmed.strip_suffix('h') {
        let v: i64 = num
            .parse()
            .map_err(|_| format!("invalid duration: {raw}"))?;
        return Ok(v.saturating_mul(3_600_000).max(0));
    }
    if let Some(num) = trimmed.strip_suffix('d') {
        let v: i64 = num
            .parse()
            .map_err(|_| format!("invalid duration: {raw}"))?;
        return Ok(v.saturating_mul(86_400_000).max(0));
    }
    Err(format!(
        "invalid duration '{raw}' (expected suffix ms, s, m, h, or d)"
    ))
}

/// Request specification for `execute_unified_query`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedQuerySpec {
    pub domain: QueryDomain,
    pub since_ms: Option<i64>,
    pub where_clauses: Vec<String>,
    pub group_by: Vec<String>,
    pub agg_specs: Vec<String>,
    pub limit: usize,
}

impl Default for UnifiedQuerySpec {
    fn default() -> Self {
        Self {
            domain: QueryDomain::Metrics,
            since_ms: None,
            where_clauses: Vec::new(),
            group_by: Vec::new(),
            agg_specs: Vec::new(),
            limit: 200,
        }
    }
}

/// Compiles a validated SQL query for DataFusion table `t`.
pub fn build_unified_sql(
    spec: &UnifiedQuerySpec,
    default_order: Option<&str>,
) -> Result<String, String> {
    let mut predicates = Vec::new();
    if let Some(since_ms) = spec.since_ms
        && matches!(
            spec.domain,
            QueryDomain::Metrics | QueryDomain::Logs | QueryDomain::Traces | QueryDomain::Fs
        )
    {
        predicates.push(format!("timestamp_ms >= {since_ms}"));
    }
    for raw in &spec.where_clauses {
        let (column, operator, value) = Predicate::split_raw(raw)?;
        if let Some(attr) = resolve_attr_target(spec.domain, column)? {
            predicates.push(format_attr_predicate(
                &attr.str_expr(spec.domain),
                &attr.num_expr(),
                operator,
                value,
                attr.is_numeric,
            ));
        } else {
            validate_ident(column)?;
            let predicate = Predicate {
                column,
                operator,
                value,
            };
            let data_type = spec
                .domain
                .field_type(&predicate.column.to_ascii_lowercase())
                .ok_or_else(|| format!("unknown {} field '{}'", spec.domain, predicate.column))?;
            predicates.push(predicate.to_sql(data_type)?);
        }
    }

    let where_sql = if predicates.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", predicates.join(" AND "))
    };

    let mut group_select = Vec::new();
    let mut group_exprs = Vec::new();
    let mut group_order = Vec::new();
    for col in &spec.group_by {
        match resolve_attr_target(spec.domain, col)? {
            None => {
                validate_ident(col)?;
                group_select.push(col.clone());
                group_exprs.push(col.clone());
                group_order.push(col.clone());
            }
            Some(attr) => {
                let expr = attr.str_expr(spec.domain);
                group_select.push(format!("{expr} AS {}", attr.alias));
                group_exprs.push(expr);
                group_order.push(attr.alias);
            }
        }
    }

    let limit = spec.limit.clamp(1, 5000);
    if !group_select.is_empty() || !spec.agg_specs.is_empty() {
        let mut select_items = group_select;
        if spec.agg_specs.is_empty() {
            select_items.push("COUNT(*) AS count".into());
        } else {
            for raw_agg in &spec.agg_specs {
                select_items.push(parse_agg_expr_inner(raw_agg, Some(spec.domain))?);
            }
        }
        let group_sql = if group_exprs.is_empty() {
            String::new()
        } else {
            format!(" GROUP BY {}", group_exprs.join(", "))
        };
        let order_sql = if group_order.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", group_order.join(", "))
        };
        Ok(format!(
            "SELECT {} FROM t{where_sql}{group_sql}{order_sql} LIMIT {limit}",
            select_items.join(", ")
        ))
    } else {
        let order_sql = default_order
            .map(|o| format!(" ORDER BY {o}"))
            .unwrap_or_default();
        Ok(format!(
            "SELECT * FROM t{where_sql}{order_sql} LIMIT {limit}"
        ))
    }
}

/// Validates an ASCII SQL column identifier.
pub fn validate_ident(name: &str) -> Result<(), String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("invalid column identifier '{name}'"));
    }
    Ok(())
}

/// Validates a sovereign convention or custom JSON attribute key (`a-z`, `A-Z`, `0-9`, `_`, `.`, `-`).
pub fn validate_attr_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 128
        || key.contains("..")
        || key.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!("invalid attribute key '{key}'"));
    }
    let bytes = key.as_bytes();
    let is_edge = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let is_body = |b: u8| is_edge(b) || b == b'.' || b == b'-';
    if !is_edge(bytes[0]) || !is_edge(bytes[bytes.len() - 1]) || !bytes.iter().copied().all(is_body)
    {
        return Err(format!("invalid attribute key '{key}'"));
    }
    Ok(())
}

struct AttrTarget {
    json_col: &'static str,
    key: String,
    alias: String,
    is_correlation: bool,
    is_numeric: bool,
}

impl AttrTarget {
    fn str_expr(&self, domain: QueryDomain) -> String {
        if self.is_correlation {
            match domain {
                QueryDomain::Traces => "COALESCE(fabric_attr_str(attributes_json, 'correlation_id'), fabric_attr_str(attributes_json, 'context_run_id'), trace_id)".into(),
                QueryDomain::Logs => "COALESCE(fabric_attr_str(attributes_json, 'correlation_id'), fabric_attr_str(attributes_json, 'context_run_id'))".into(),
                QueryDomain::Metrics => "COALESCE(fabric_attr_str(labels_json, 'correlation_id'), fabric_attr_str(labels_json, 'context_run_id'))".into(),
                _ => unreachable!("non-attribute domains rejected earlier"),
            }
        } else {
            format!("fabric_attr_str({}, '{}')", self.json_col, self.key)
        }
    }

    fn num_expr(&self) -> String {
        format!("fabric_attr_num({}, '{}')", self.json_col, self.key)
    }
}

fn resolve_attr_target(domain: QueryDomain, raw: &str) -> Result<Option<AttrTarget>, String> {
    if validate_ident(raw).is_ok() && raw != "correlation_id" {
        return Ok(None);
    }
    if raw != "correlation_id" && !raw.starts_with("attr.") && !raw.contains('.') {
        validate_ident(raw)?;
        unreachable!("validate_ident already returned Err");
    }
    let key = raw.strip_prefix("attr.").unwrap_or(raw);
    validate_attr_key(key)?;
    let json_col = match domain {
        QueryDomain::Metrics => "labels_json",
        QueryDomain::Logs | QueryDomain::Traces => "attributes_json",
        QueryDomain::Units | QueryDomain::Fs | QueryDomain::Agents => {
            return Err(format!(
                "domain '{domain}' has no JSON attribute column for '{raw}'"
            ));
        }
    };
    let alias = key.replace(['.', '-'], "_");
    validate_ident(&alias)?;
    Ok(Some(AttrTarget {
        json_col,
        key: key.to_owned(),
        alias,
        is_correlation: key == "correlation_id",
        is_numeric: crate::conventions::NUMERIC.contains(&key),
    }))
}

fn format_attr_predicate(
    str_expr: &str,
    num_expr: &str,
    operator: &str,
    value: &str,
    default_numeric: bool,
) -> String {
    if operator == "~" {
        let escaped = value.replace('\'', "''");
        return format!("CAST({str_expr} AS VARCHAR) LIKE '%{escaped}%'");
    }
    let allow_numeric = matches!(operator, ">" | ">=" | "<" | "<=")
        || (matches!(operator, "=" | "!=") && default_numeric);
    if allow_numeric {
        if let Ok(int_val) = value.parse::<i64>() {
            return format!("{num_expr} {operator} {int_val}");
        }
        if let Ok(num) = value.parse::<f64>()
            && num.is_finite()
        {
            let normalized = if num == 0.0 { 0.0 } else { num };
            return format!("{num_expr} {operator} {normalized}");
        }
    }
    format!("{str_expr} {operator} {}", quote_sql_str(value))
}

/// Parses one `--where` predicate for a specific telemetry domain, supporting JSON attributes.
pub fn parse_where_predicate_for_domain(domain: QueryDomain, raw: &str) -> Result<String, String> {
    let (column, operator, value) = Predicate::split_raw(raw)?;
    match resolve_attr_target(domain, column)? {
        None => {
            validate_ident(column)?;
            parse_where_predicate(raw)
        }
        Some(attr) => Ok(format_attr_predicate(
            &attr.str_expr(domain),
            &attr.num_expr(),
            operator,
            value,
            attr.is_numeric,
        )),
    }
}

fn quote_sql_str(val: &str) -> String {
    format!("'{}'", val.replace('\'', "''"))
}

struct Predicate<'a> {
    column: &'a str,
    operator: &'static str,
    value: &'a str,
}

impl<'a> Predicate<'a> {
    fn split_raw(raw: &'a str) -> Result<(&'a str, &'static str, &'a str), String> {
        let trimmed = raw.trim();
        let best = ["!=", ">=", "<=", "=", ">", "<", "~"]
            .into_iter()
            .filter_map(|operator| {
                trimmed
                    .find(operator)
                    .map(|pos| (pos, std::cmp::Reverse(operator.len()), operator))
            })
            .min();
        let Some((pos, _, operator)) = best else {
            return Err(format!(
                "invalid --where clause '{raw}' (expected col=val, col!=val, col>num, or col~substr)"
            ));
        };
        Ok((
            trimmed[..pos].trim(),
            operator,
            trimmed[pos + operator.len()..].trim(),
        ))
    }

    fn parse(raw: &'a str) -> Result<Self, String> {
        let (column, operator, value) = Self::split_raw(raw)?;
        validate_ident(column)?;
        Ok(Self {
            column,
            operator,
            value,
        })
    }

    fn to_sql(&self, data_type: ColumnType) -> Result<String, String> {
        let Self {
            column,
            operator,
            value,
        } = *self;
        if operator == "~" {
            let pattern = quote_sql_str(&format!("%{value}%"));
            return Ok(format!("CAST({column} AS VARCHAR) LIKE {pattern}"));
        }
        let literal = match data_type {
            ColumnType::Utf8 => Some(quote_sql_str(value)),
            ColumnType::Boolean if matches!(operator, "=" | "!=") => value
                .to_ascii_lowercase()
                .parse::<bool>()
                .ok()
                .map(|parsed| parsed.to_string()),
            ColumnType::Boolean => {
                return Err(format!(
                    "operator '{operator}' is invalid for Boolean field '{column}'"
                ));
            }
            ColumnType::Int64 => value.parse::<i64>().ok().map(|parsed| parsed.to_string()),
            ColumnType::UInt32 => value.parse::<u32>().ok().map(|parsed| parsed.to_string()),
            ColumnType::UInt64 => value.parse::<u64>().ok().map(|parsed| parsed.to_string()),
            ColumnType::Float64 => value
                .parse::<f64>()
                .ok()
                .filter(|parsed| parsed.is_finite())
                .map(|parsed| {
                    if parsed == 0.0 {
                        "0".into()
                    } else {
                        parsed.to_string()
                    }
                }),
        };
        literal
            .map(|literal| format!("{column} {operator} {literal}"))
            .ok_or_else(|| format!("invalid {data_type} value '{value}' for field '{column}'"))
    }
}

/// Compiles an isolated `--where` fragment. Use `build_unified_sql` to enforce a domain's schema.
pub fn parse_where_predicate(raw: &str) -> Result<String, String> {
    let predicate = Predicate::parse(raw)?;
    let Predicate {
        column,
        operator,
        value,
    } = predicate;
    let legacy_numeric_column = matches!(
        column,
        "timestamp_ms"
            | "value"
            | "duration_ms"
            | "pid"
            | "bytes_delta"
            | "size_bytes"
            | "rss_bytes"
            | "memory_current_bytes"
            | "memory_high_bytes"
            | "memory_max_bytes"
            | "pids_current"
            | "restart_count"
            | "used_bytes"
            | "available_bytes"
            | "used_pct"
    );
    if matches!(operator, ">" | ">=" | "<" | "<=")
        || (matches!(operator, "=" | "!=") && legacy_numeric_column)
    {
        if let Ok(number) = value.parse::<i64>() {
            return Ok(format!("{column} {operator} {number}"));
        }
        if let Ok(number) = value.parse::<f64>()
            && number.is_finite()
        {
            let normalized = if number == 0.0 { 0.0 } else { number };
            return Ok(format!("{column} {operator} {normalized}"));
        }
    }
    Predicate {
        column,
        operator,
        value,
    }
    .to_sql(ColumnType::Utf8)
}

/// Compiles an isolated `--agg` expression. Use `build_unified_sql` to validate
/// percentile columns against the selected schema and guard floating-point inputs.
pub fn parse_agg_expr(raw: &str) -> Result<String, String> {
    parse_agg_expr_inner(raw, None)
}

fn parse_agg_expr_inner(raw: &str, domain: Option<QueryDomain>) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("count") || trimmed.eq_ignore_ascii_case("count(*)") {
        return Ok("COUNT(*) AS count".into());
    }
    let normalized = trimmed
        .strip_suffix(')')
        .and_then(|s| s.split_once('('))
        .or_else(|| trimmed.split_once(':'));
    let Some((func, col)) = normalized else {
        return Err(format!(
            "invalid --agg spec '{raw}' (expected count, sum:col, avg:col, min:col, max:col, p50:col, p90:col, p95:col, or p99:col)"
        ));
    };
    let col = col.trim();
    let func = func.trim().to_ascii_lowercase();
    if let Some(dom) = domain
        && let Some(attr) = resolve_attr_target(dom, col)?
    {
        return match func.as_str() {
            "sum" => Ok(format!("SUM({}) AS sum_{}", attr.num_expr(), attr.alias)),
            "min" => Ok(format!("MIN({}) AS min_{}", attr.num_expr(), attr.alias)),
            "max" => Ok(format!("MAX({}) AS max_{}", attr.num_expr(), attr.alias)),
            "avg" => Ok(format!("AVG({}) AS avg_{}", attr.num_expr(), attr.alias)),
            "count" => Ok(format!(
                "COUNT({}) AS count_{}",
                attr.str_expr(dom),
                attr.alias
            )),
            "p50" | "p90" | "p95" | "p99" => Err(format!(
                "percentile requires a numeric {dom} field, but '{col}' is a JSON attribute"
            )),
            other => Err(format!("unsupported aggregate '{other}'")),
        };
    }
    validate_ident(col)?;
    let percentile = match func.as_str() {
        "p50" => "0.5",
        "p90" => "0.9",
        "p95" => "0.95",
        "p99" => "0.99",
        "sum" => return Ok(format!("SUM({col}) AS sum_{col}")),
        "min" => return Ok(format!("MIN({col}) AS min_{col}")),
        "max" => return Ok(format!("MAX({col}) AS max_{col}")),
        "avg" => return Ok(format!("AVG({col}) AS avg_{col}")),
        "count" => return Ok(format!("COUNT({col}) AS count_{col}")),
        other => return Err(format!("unsupported aggregate '{other}'")),
    };

    let alias = format!("{func}_{col}");
    if let Some(domain) = domain {
        let data_type = domain
            .field_type(&col.to_ascii_lowercase())
            .ok_or_else(|| format!("unknown {domain} field '{col}'"))?;
        match data_type {
            ColumnType::Float64 => {
                // The digest sums centroid means times weights and interpolates
                // between means. Even 2^78 samples at this magnitude leave
                // more than 5x headroom in f64. That count covers the local
                // snapshot limit (16,384 files), with i64 row counts, plus live
                // rows. The difference between any two allowed means also fits.
                // Arrow's total ordering places either sign of NaN outside it.
                // Null out the percentile for the whole group if any input is
                // unsafe, while keeping those inputs away from the digest.
                let range = "BETWEEN -1e284 AND 1e284";
                return Ok(format!(
                    "CASE WHEN MAX(CASE WHEN {col} NOT {range} THEN 1 END) IS NULL THEN \
                     APPROX_PERCENTILE_CONT({percentile}) WITHIN GROUP \
                     (ORDER BY CASE WHEN {col} {range} THEN {col} END) END AS {alias}"
                ));
            }
            ColumnType::Int64 | ColumnType::UInt32 | ColumnType::UInt64 => {}
            data_type => {
                return Err(format!(
                    "percentile requires a numeric {domain} field, but '{col}' has type {data_type}"
                ));
            }
        }
    }
    Ok(format!(
        "APPROX_PERCENTILE_CONT({percentile}) WITHIN GROUP (ORDER BY {col}) AS {alias}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_predicate_preserves_legacy_domainless_behavior() {
        for (input, expected) in [
            ("custom>2", "custom > 2"),
            ("custom=2", "custom = '2'"),
            ("pid=42", "pid = 42"),
            ("PID=42", "PID = '42'"),
            ("transient=true", "transient = 'true'"),
            ("main_pid=42", "main_pid = '42'"),
            ("value=not-a-number", "value = 'not-a-number'"),
            (
                "message~it's=ok",
                "CAST(message AS VARCHAR) LIKE '%it''s=ok%'",
            ),
        ] {
            assert_eq!(parse_where_predicate(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn non_finite_float_predicates_are_quoted_never_emitted_raw() {
        for raw in ["value>NaN", "value>=inf", "value<-inf", "value<Infinity"] {
            let sql = parse_where_predicate(raw).unwrap();
            assert!(
                sql.contains('\''),
                "expected quoted literal for {raw}, got {sql}"
            );
        }
        assert_eq!(parse_where_predicate("value>12.5").unwrap(), "value > 12.5");
        assert_eq!(parse_where_predicate("value=-0.0").unwrap(), "value = 0");
        assert_eq!(
            parse_where_predicate("value=1e5").unwrap(),
            "value = 100000"
        );
        assert_eq!(
            parse_where_predicate("trace_id=007").unwrap(),
            "trace_id = '007'"
        );
        assert_eq!(
            parse_where_predicate("message~a=b").unwrap(),
            "CAST(message AS VARCHAR) LIKE '%a=b%'"
        );
    }

    #[test]
    fn percentile_agg_specs_compile_and_reject_bad_identifiers() {
        for (name, quantile) in [
            ("p50", "0.5"),
            ("p90", "0.9"),
            ("p95", "0.95"),
            ("p99", "0.99"),
        ] {
            let expected = format!(
                "APPROX_PERCENTILE_CONT({quantile}) WITHIN GROUP (ORDER BY duration_ms) AS {name}_duration_ms"
            );
            assert_eq!(
                parse_agg_expr(&format!("{name}:duration_ms")).unwrap(),
                expected
            );
            assert_eq!(
                parse_agg_expr(&format!("{}(duration_ms)", name.to_ascii_uppercase())).unwrap(),
                expected
            );
        }
        assert!(parse_agg_expr("p95:value; DROP TABLE t").is_err());
        assert!(parse_agg_expr("p42:value").is_err());
    }
    #[test]
    fn percentile_targets_are_validated_in_the_selected_schema() {
        for (domain, agg, expected_error) in [
            (QueryDomain::Logs, "p95:duration_ms", "unknown logs field"),
            (
                QueryDomain::Logs,
                "p95:message",
                "requires a numeric logs field",
            ),
            (
                QueryDomain::Units,
                "p50(transient)",
                "requires a numeric units field",
            ),
            (
                QueryDomain::Metrics,
                "p95:value;select",
                "invalid column identifier",
            ),
            (QueryDomain::Metrics, "p100:value", "unsupported aggregate"),
        ] {
            let spec = UnifiedQuerySpec {
                domain,
                agg_specs: vec![agg.into()],
                ..Default::default()
            };
            assert!(
                build_unified_sql(&spec, None)
                    .unwrap_err()
                    .contains(expected_error)
            );
        }

        for (domain, agg) in [
            (QueryDomain::Traces, "P95(DURATION_MS)"),
            (QueryDomain::Metrics, "p99:pid"),
            (QueryDomain::Fs, "p90:size_bytes"),
            (QueryDomain::Logs, "p50:timestamp_ms"),
        ] {
            let spec = UnifiedQuerySpec {
                domain,
                agg_specs: vec![agg.into()],
                ..Default::default()
            };
            assert!(build_unified_sql(&spec, None).is_ok(), "{agg}");
        }
    }
}

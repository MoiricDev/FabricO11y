//! Sans-I/O columnar filter, bounded top-K sort, hash group-by, and Exact/`FastDDSketch<512>` aggregator.
//!
//! Operates directly over Arrow `RecordBatch` streams with strict `GreedyMemoryPool`
//! reservation accounting, `O(R log L)` bounded raw scans, and `O(R + G log G)` group-by.

use crate::columnar_plan::{
    AggKind, AggTarget, AttrPredTarget, CompOp, CompiledPlan, CompiledPredicate, GroupExpr,
    OrderKey, PredTarget, ScalarCell, extract_attr_num, extract_attr_str, extract_correlation_id,
    read_utf8_cell,
};
use crate::memory_pool::{GreedyMemoryPool, MemoryConsumer, MemoryReservation};
use arrow::array::{
    Array, ArrayRef, BooleanArray, BooleanBuilder, Float64Array, Float64Builder, Int64Array,
    Int64Builder, StringBuilder, UInt32Array, UInt32Builder, UInt64Array, UInt64Builder,
};
use arrow::datatypes::DataType;
use arrow::record_batch::RecordBatch;
use fabric_core::FastDDSketch;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

const EXACT_QUANTILE_CAP: usize = 256;
const SAFE_F64_BOUND: f64 = 1e284;

/// Exact small-sample / `FastDDSketch<512>` large-stream quantile accumulator.
#[derive(Debug)]
enum QuantileState {
    Exact(Vec<f64>),
    Sketch {
        pos: Box<FastDDSketch<512>>,
        neg: Box<FastDDSketch<512>>,
        zeros: u64,
        min: f64,
        max: f64,
    },
}

/// Streaming quantile accumulator enforcing IEEE `[-1e284, 1e284]` safety for `Float64` columns.
#[derive(Debug)]
pub struct QuantileAcc {
    state: QuantileState,
    poisoned: bool,
    is_float_col: bool,
}

impl QuantileAcc {
    /// Creates an empty quantile accumulator (`O(1)` time, `0 B` heap initially).
    #[must_use]
    pub fn new(is_float_col: bool) -> Self {
        Self {
            state: QuantileState::Exact(Vec::new()),
            poisoned: false,
            is_float_col,
        }
    }

    /// Inserts a numeric sample and returns incremental heap bytes allocated (`O(1)` amortized).
    pub fn push(&mut self, raw: f64) -> usize {
        if self.poisoned {
            return 0;
        }
        if self.is_float_col && (!raw.is_finite() || raw.abs() > SAFE_F64_BOUND) {
            self.poisoned = true;
            return 0;
        }
        let val = if raw == 0.0 { 0.0 } else { raw };
        match &mut self.state {
            QuantileState::Exact(buf) => {
                if buf.len() < EXACT_QUANTILE_CAP {
                    let prev_cap = buf.capacity();
                    buf.push(val);
                    buf.capacity()
                        .saturating_sub(prev_cap)
                        .saturating_mul(std::mem::size_of::<f64>())
                } else {
                    let mut pos = Box::new(FastDDSketch::<512>::default());
                    let mut neg = Box::new(FastDDSketch::<512>::default());
                    let mut zeros = 0u64;
                    let mut min = f64::INFINITY;
                    let mut max = f64::NEG_INFINITY;
                    let prev_bytes = buf.capacity().saturating_mul(std::mem::size_of::<f64>());
                    for &v in buf.iter().chain(std::iter::once(&val)) {
                        min = min.min(v);
                        max = max.max(v);
                        if v > 0.0 {
                            pos.insert(v);
                        } else if v < 0.0 {
                            neg.insert(-v);
                        } else {
                            zeros = zeros.saturating_add(1);
                        }
                    }
                    self.state = QuantileState::Sketch {
                        pos,
                        neg,
                        zeros,
                        min,
                        max,
                    };
                    (2 * std::mem::size_of::<FastDDSketch<512>>()).saturating_sub(prev_bytes)
                }
            }
            QuantileState::Sketch {
                pos,
                neg,
                zeros,
                min,
                max,
            } => {
                *min = (*min).min(val);
                *max = (*max).max(val);
                if val > 0.0 {
                    pos.insert(val);
                } else if val < 0.0 {
                    neg.insert(-val);
                } else {
                    *zeros = zeros.saturating_add(1);
                }
                0
            }
        }
    }

    /// Evaluates continuous quantile `q` in `[0.0, 1.0]`, returning `None` if empty or poisoned.
    #[must_use]
    pub fn quantile(&self, q: f64) -> Option<f64> {
        if self.poisoned {
            return None;
        }
        let q = q.clamp(0.0, 1.0);
        match &self.state {
            QuantileState::Exact(buf) => {
                if buf.is_empty() {
                    return None;
                }
                if buf.len() == 1 {
                    return Some(buf[0]);
                }
                let mut sorted = buf.clone();
                sorted.sort_by(f64::total_cmp);
                let n = sorted.len();
                let target = q * (n as f64);
                if target <= 0.5 {
                    return Some(sorted[0]);
                }
                if target >= (n as f64) - 0.5 {
                    return Some(sorted[n - 1]);
                }
                let idx_f = target - 0.5;
                let lo = (idx_f.floor() as usize).min(n - 2);
                let frac = idx_f - (lo as f64);
                let a = sorted[lo];
                let b = sorted[lo + 1];
                let interp = a * (1.0 - frac) + b * frac;
                Some(if interp == 0.0 { 0.0 } else { interp })
            }
            QuantileState::Sketch {
                pos,
                neg,
                zeros,
                min,
                max,
            } => {
                let n_neg = neg.count();
                let n_pos = pos.count();
                let total = n_neg.saturating_add(*zeros).saturating_add(n_pos);
                if total == 0 {
                    return None;
                }
                if q == 0.0 {
                    return Some(*min);
                }
                if q == 1.0 {
                    return Some(*max);
                }
                let rank = ((q * (total as f64)).ceil() as u64).max(1);
                if rank <= n_neg {
                    let inv_q = 1.0 - (rank as f64) / (n_neg as f64);
                    neg.quantile(inv_q).map(|v| (-v).clamp(*min, 0.0))
                } else if rank <= n_neg.saturating_add(*zeros) {
                    Some(0.0)
                } else {
                    let pos_rank = rank - n_neg - *zeros;
                    let pos_q = (pos_rank as f64) / (n_pos as f64);
                    pos.quantile(pos_q).map(|v| v.clamp(0.0, *max))
                }
            }
        }
    }
}

#[derive(Debug)]
enum ScalarAggState {
    Count(i64),
    SumInt64 { sum: i64, has_val: bool },
    SumUInt64 { sum: u64, has_val: bool },
    SumFloat64 { sum: f64, has_val: bool },
    Avg { sum: f64, count: u64 },
    Min(Option<ScalarCell>),
    Max(Option<ScalarCell>),
    QuantileRef { slot: usize, q: f64 },
}

#[derive(Debug)]
struct GroupState {
    aggs: Vec<ScalarAggState>,
    quantiles: Vec<QuantileAcc>,
}

impl GroupState {
    fn new(plan: &CompiledPlan) -> Self {
        let aggs = plan
            .aggs
            .iter()
            .map(|a| match &a.kind {
                AggKind::CountStar | AggKind::Count(_) => ScalarAggState::Count(0),
                AggKind::Sum(_) => match a.out_type {
                    DataType::Int64 => ScalarAggState::SumInt64 {
                        sum: 0,
                        has_val: false,
                    },
                    DataType::UInt64 => ScalarAggState::SumUInt64 {
                        sum: 0,
                        has_val: false,
                    },
                    _ => ScalarAggState::SumFloat64 {
                        sum: 0.0,
                        has_val: false,
                    },
                },
                AggKind::Avg(_) => ScalarAggState::Avg { sum: 0.0, count: 0 },
                AggKind::Min(_) => ScalarAggState::Min(None),
                AggKind::Max(_) => ScalarAggState::Max(None),
                AggKind::Quantile { slot, q, .. } => {
                    ScalarAggState::QuantileRef { slot: *slot, q: *q }
                }
            })
            .collect();
        let quantiles = plan
            .quantile_columns
            .iter()
            .map(|(_, dt)| QuantileAcc::new(matches!(dt, DataType::Float64)))
            .collect();
        Self { aggs, quantiles }
    }

    fn base_memory_bytes(plan: &CompiledPlan) -> usize {
        128_usize
            .saturating_add(plan.aggs.len().saturating_mul(64))
            .saturating_add(plan.quantile_columns.len().saturating_mul(512))
    }
}

struct RankedRow {
    order_keys: Vec<(ScalarCell, bool)>,
    seq: u64,
    cells: Vec<ScalarCell>,
    approx_bytes: usize,
}

impl PartialEq for RankedRow {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for RankedRow {}

impl Ord for RankedRow {
    fn cmp(&self, other: &Self) -> Ordering {
        // Max-heap keeps the *worst* row at the root so we can evict it when len > limit.
        for ((a, desc), (b, _)) in self.order_keys.iter().zip(other.order_keys.iter()) {
            let ord = if *desc { b.cmp(a) } else { a.cmp(b) };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        self.seq.cmp(&other.seq)
    }
}

impl PartialOrd for RankedRow {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Stateful streaming columnar executor consuming Arrow `RecordBatch`es under `GreedyMemoryPool`.
pub struct ColumnarExecutor {
    plan: CompiledPlan,
    dedup_union: bool,
    seen_union_rows: HashSet<Vec<ScalarCell>>,
    union_res: MemoryReservation,
    groups: HashMap<Vec<ScalarCell>, GroupState>,
    group_res: MemoryReservation,
    raw_heap: BinaryHeap<RankedRow>,
    raw_seq: u64,
    raw_res: MemoryReservation,
    raw_used_bytes: usize,
    max_result_bytes: usize,
}

impl ColumnarExecutor {
    /// Creates a new executor bound to `pool` and `max_result_bytes`.
    #[must_use]
    pub fn new(
        plan: CompiledPlan,
        dedup_union: bool,
        pool: &Arc<GreedyMemoryPool>,
        max_result_bytes: usize,
    ) -> Self {
        Self {
            plan,
            dedup_union,
            seen_union_rows: HashSet::new(),
            union_res: MemoryConsumer::new("ColumnarUnionDedup").register(pool),
            groups: HashMap::new(),
            group_res: MemoryConsumer::new("ColumnarGroupBy").register(pool),
            raw_heap: BinaryHeap::new(),
            raw_seq: 0,
            raw_res: MemoryConsumer::new("ColumnarRawTopK").register(pool),
            raw_used_bytes: 0,
            max_result_bytes,
        }
    }

    /// Returns `true` when an un-ordered raw scan has already filled its `LIMIT`.
    #[must_use]
    pub fn is_saturated(&self) -> bool {
        !self.plan.is_aggregate()
            && self.plan.order_by.is_empty()
            && self.raw_heap.len() >= self.plan.limit
    }

    /// Ingests one `RecordBatch`, using `proj_map` when the batch was projection-pushed.
    pub fn ingest_batch(
        &mut self,
        batch: &RecordBatch,
        proj_map: Option<&[usize]>,
    ) -> Result<(), String> {
        let num_rows = batch.num_rows();
        if num_rows == 0 {
            return Ok(());
        }

        let col_map = build_col_map(self.plan.input_schema.fields().len(), proj_map);

        // Fast path: empty projection COUNT(*) with no predicates and no group-by.
        if self.plan.predicates.is_empty()
            && self.plan.group_by.is_empty()
            && self.plan.aggs.len() == 1
            && matches!(self.plan.aggs[0].kind, AggKind::CountStar)
            && !self.dedup_union
        {
            let key = Vec::new();
            if !self.groups.contains_key(&key) {
                self.group_res
                    .try_grow(GroupState::base_memory_bytes(&self.plan))?;
                self.groups.insert(key.clone(), GroupState::new(&self.plan));
            }
            if let Some(state) = self.groups.get_mut(&key)
                && let ScalarAggState::Count(c) = &mut state.aggs[0]
            {
                *c = c.saturating_add(i64::try_from(num_rows).unwrap_or(i64::MAX));
            }
            return Ok(());
        }

        for row in 0..num_rows {
            if self.is_saturated() {
                break;
            }
            if !eval_predicates(&self.plan.predicates, batch, &col_map, row)? {
                continue;
            }
            if self.dedup_union {
                let full_row = read_full_row(batch, row)?;
                let row_bytes = estimate_cells_bytes(&full_row).saturating_add(64);
                if self.seen_union_rows.contains(&full_row) {
                    continue;
                }
                self.union_res.try_grow(row_bytes)?;
                self.seen_union_rows.insert(full_row);
            }

            if self.plan.is_aggregate() {
                self.ingest_agg_row(batch, &col_map, row)?;
            } else {
                self.ingest_raw_row(batch, row)?;
            }
        }
        Ok(())
    }

    fn ingest_raw_row(&mut self, batch: &RecordBatch, row: usize) -> Result<(), String> {
        let mut order_keys = Vec::with_capacity(self.plan.order_by.len());
        for &OrderKey { col_idx, desc } in &self.plan.order_by {
            let cell = ScalarCell::from_array(batch.column(col_idx), row)?;
            order_keys.push((cell, desc));
        }

        if self.raw_heap.len() >= self.plan.limit
            && !self.plan.order_by.is_empty()
            && let Some(worst) = self.raw_heap.peek()
        {
            let mut candidate_ord = Ordering::Equal;
            for ((a, desc), (b, _)) in order_keys.iter().zip(worst.order_keys.iter()) {
                let ord = if *desc { b.cmp(a) } else { a.cmp(b) };
                if ord != Ordering::Equal {
                    candidate_ord = ord;
                    break;
                }
            }
            if candidate_ord != Ordering::Less {
                return Ok(());
            }
        }

        let cells = read_full_row(batch, row)?;
        let approx_bytes = estimate_cells_bytes(&cells)
            .saturating_mul(2)
            .saturating_add(order_keys.len().saturating_mul(32))
            .saturating_add(128);
        let seq = self.raw_seq;
        self.raw_seq = self.raw_seq.saturating_add(1);

        let entry = RankedRow {
            order_keys,
            seq,
            cells,
            approx_bytes,
        };

        if self.raw_heap.len() < self.plan.limit {
            let next_used = self
                .raw_used_bytes
                .checked_add(approx_bytes)
                .filter(|&u| u <= self.max_result_bytes)
                .ok_or_else(|| {
                    format!(
                        "unified query result exceeds maximum retained budget ({} bytes)",
                        self.max_result_bytes
                    )
                })?;
            self.raw_res.try_grow(approx_bytes)?;
            self.raw_used_bytes = next_used;
            self.raw_heap.push(entry);
        } else if let Some(evicted) = self.raw_heap.pop() {
            self.raw_used_bytes = self.raw_used_bytes.saturating_sub(evicted.approx_bytes);
            self.raw_res.shrink(evicted.approx_bytes);
            let next_used = self
                .raw_used_bytes
                .checked_add(approx_bytes)
                .filter(|&u| u <= self.max_result_bytes)
                .ok_or_else(|| {
                    format!(
                        "unified query result exceeds maximum retained budget ({} bytes)",
                        self.max_result_bytes
                    )
                })?;
            self.raw_res.try_grow(approx_bytes)?;
            self.raw_used_bytes = next_used;
            self.raw_heap.push(entry);
        }
        Ok(())
    }

    fn ingest_agg_row(
        &mut self,
        batch: &RecordBatch,
        col_map: &[Option<usize>],
        row: usize,
    ) -> Result<(), String> {
        let mut key = Vec::with_capacity(self.plan.group_by.len());
        for g in &self.plan.group_by {
            match g {
                GroupExpr::Column { col_idx, .. } => {
                    let pos = col_map[*col_idx].ok_or("missing group column in batch")?;
                    key.push(ScalarCell::from_array(batch.column(pos), row)?);
                }
                GroupExpr::AttrStr {
                    json_col_idx,
                    trace_id_idx,
                    key: attr_key,
                    is_correlation,
                    ..
                } => {
                    let jpos = col_map[*json_col_idx].ok_or("missing JSON column in batch")?;
                    let raw_json = read_utf8_cell(batch.column(jpos), row);
                    let val = if *is_correlation {
                        let tid = trace_id_idx
                            .and_then(|ti| col_map[ti])
                            .and_then(|tp| read_utf8_cell(batch.column(tp), row));
                        extract_correlation_id(raw_json, tid)
                    } else {
                        extract_attr_str(raw_json, attr_key)
                    };
                    key.push(match val {
                        Some(s) => ScalarCell::Utf8(s),
                        None => ScalarCell::Null,
                    });
                }
            }
        }

        if !self.groups.contains_key(&key) {
            let group_bytes = estimate_cells_bytes(&key)
                .saturating_add(GroupState::base_memory_bytes(&self.plan));
            self.group_res.try_grow(group_bytes)?;
            self.groups.insert(key.clone(), GroupState::new(&self.plan));
        }

        let state = self
            .groups
            .get_mut(&key)
            .ok_or("group state missing after insert")?;

        let mut extra_bytes = 0usize;
        let mut freed_bytes = 0usize;
        for (slot_idx, (col_idx, dt)) in self.plan.quantile_columns.iter().enumerate() {
            let pos = col_map[*col_idx].ok_or("missing quantile column in batch")?;
            if let Some(num) = read_numeric_as_f64(batch.column(pos), dt, row)? {
                extra_bytes = extra_bytes.saturating_add(state.quantiles[slot_idx].push(num));
            }
        }

        for (agg_expr, acc) in self.plan.aggs.iter().zip(state.aggs.iter_mut()) {
            match (&agg_expr.kind, acc) {
                (AggKind::CountStar, ScalarAggState::Count(c)) => {
                    *c = c.saturating_add(1);
                }
                (AggKind::Count(target), ScalarAggState::Count(c)) => {
                    if !matches!(
                        eval_agg_target(target, batch, col_map, row)?,
                        ScalarCell::Null
                    ) {
                        *c = c.saturating_add(1);
                    }
                }
                (AggKind::Sum(target), ScalarAggState::SumInt64 { sum, has_val }) => {
                    if let ScalarCell::Int64(v) = eval_agg_target(target, batch, col_map, row)? {
                        *sum = sum.wrapping_add(v);
                        *has_val = true;
                    }
                }
                (AggKind::Sum(target), ScalarAggState::SumUInt64 { sum, has_val }) => {
                    match eval_agg_target(target, batch, col_map, row)? {
                        ScalarCell::UInt64(v) => {
                            *sum = sum.wrapping_add(v);
                            *has_val = true;
                        }
                        ScalarCell::UInt32(v) => {
                            *sum = sum.wrapping_add(u64::from(v));
                            *has_val = true;
                        }
                        _ => {}
                    }
                }
                (AggKind::Sum(target), ScalarAggState::SumFloat64 { sum, has_val }) => {
                    if let ScalarCell::Float64(v) = eval_agg_target(target, batch, col_map, row)? {
                        *sum += v;
                        *has_val = true;
                    }
                }
                (AggKind::Avg(target), ScalarAggState::Avg { sum, count }) => {
                    let val = match eval_agg_target(target, batch, col_map, row)? {
                        ScalarCell::Float64(v) => Some(v),
                        ScalarCell::Int64(v) => Some(v as f64),
                        ScalarCell::UInt32(v) => Some(f64::from(v)),
                        ScalarCell::UInt64(v) => Some(v as f64),
                        _ => None,
                    };
                    if let Some(v) = val {
                        *sum += v;
                        *count = count.saturating_add(1);
                    }
                }
                (AggKind::Min(target), ScalarAggState::Min(cur)) => {
                    let val = eval_agg_target(target, batch, col_map, row)?;
                    if !matches!(val, ScalarCell::Null) {
                        let replace = match cur {
                            None => true,
                            Some(existing) => val < *existing,
                        };
                        if replace {
                            if let Some(prev) = cur.as_ref() {
                                freed_bytes = freed_bytes.saturating_add(prev.heap_bytes());
                            }
                            extra_bytes = extra_bytes.saturating_add(val.heap_bytes());
                            *cur = Some(val);
                        }
                    }
                }
                (AggKind::Max(target), ScalarAggState::Max(cur)) => {
                    let val = eval_agg_target(target, batch, col_map, row)?;
                    if !matches!(val, ScalarCell::Null) {
                        let replace = match cur {
                            None => true,
                            Some(existing) => val > *existing,
                        };
                        if replace {
                            if let Some(prev) = cur.as_ref() {
                                freed_bytes = freed_bytes.saturating_add(prev.heap_bytes());
                            }
                            extra_bytes = extra_bytes.saturating_add(val.heap_bytes());
                            *cur = Some(val);
                        }
                    }
                }
                (AggKind::Quantile { .. }, ScalarAggState::QuantileRef { .. }) => {}
                _ => return Err("internal aggregate state mismatch".into()),
            }
        }

        if extra_bytes > freed_bytes {
            self.group_res.try_grow(extra_bytes - freed_bytes)?;
        } else if freed_bytes > extra_bytes {
            self.group_res.shrink(freed_bytes - extra_bytes);
        }
        Ok(())
    }

    /// Finalizes the sorted, limited result into Arrow `RecordBatch`es.
    pub fn finish(self) -> Result<(arrow::datatypes::SchemaRef, Vec<RecordBatch>), String> {
        let schema = Arc::clone(&self.plan.output_schema);
        let rows: Vec<Vec<ScalarCell>> = if self.plan.is_aggregate() {
            if self.groups.is_empty() && self.plan.group_by.is_empty() {
                // SQL global aggregate over 0 rows returns 1 row (counts = 0, others = NULL).
                let empty_state = GroupState::new(&self.plan);
                vec![materialize_group_row(&[], &empty_state)]
            } else {
                let mut entries: Vec<(Vec<ScalarCell>, GroupState)> =
                    self.groups.into_iter().collect();
                entries.sort_by(|(a, _), (b, _)| a.cmp(b));
                entries.truncate(self.plan.limit);
                entries
                    .into_iter()
                    .map(|(k, st)| materialize_group_row(&k, &st))
                    .collect()
            }
        } else {
            let mut items: Vec<RankedRow> = self.raw_heap.into_vec();
            items.sort();
            items.truncate(self.plan.limit);
            items.into_iter().map(|r| r.cells).collect()
        };

        if rows.is_empty() {
            return Ok((schema, Vec::new()));
        }
        let batch = build_record_batch(&schema, &rows)?;
        Ok((schema, vec![batch]))
    }
}

fn materialize_group_row(key: &[ScalarCell], state: &GroupState) -> Vec<ScalarCell> {
    let mut row = Vec::with_capacity(key.len() + state.aggs.len());
    row.extend(key.iter().cloned());
    for acc in &state.aggs {
        let cell = match acc {
            ScalarAggState::Count(c) => ScalarCell::Int64(*c),
            ScalarAggState::SumInt64 { sum, has_val } => {
                if *has_val {
                    ScalarCell::Int64(*sum)
                } else {
                    ScalarCell::Null
                }
            }
            ScalarAggState::SumUInt64 { sum, has_val } => {
                if *has_val {
                    ScalarCell::UInt64(*sum)
                } else {
                    ScalarCell::Null
                }
            }
            ScalarAggState::SumFloat64 { sum, has_val } => {
                if *has_val {
                    ScalarCell::Float64(*sum)
                } else {
                    ScalarCell::Null
                }
            }
            ScalarAggState::Avg { sum, count } => {
                if *count > 0 {
                    ScalarCell::Float64(*sum / (*count as f64))
                } else {
                    ScalarCell::Null
                }
            }
            ScalarAggState::Min(v) | ScalarAggState::Max(v) => {
                v.clone().unwrap_or(ScalarCell::Null)
            }
            ScalarAggState::QuantileRef { slot, q } => match state.quantiles[*slot].quantile(*q) {
                Some(v) => ScalarCell::Float64(v),
                None => ScalarCell::Null,
            },
        };
        row.push(cell);
    }
    row
}

fn build_record_batch(
    schema: &arrow::datatypes::SchemaRef,
    rows: &[Vec<ScalarCell>],
) -> Result<RecordBatch, String> {
    let n = rows.len();
    let mut cols: Vec<ArrayRef> = Vec::with_capacity(schema.fields().len());
    for (col_idx, field) in schema.fields().iter().enumerate() {
        let arr: ArrayRef = match field.data_type() {
            DataType::Boolean => {
                let mut b = BooleanBuilder::with_capacity(n);
                for r in rows {
                    match &r[col_idx] {
                        ScalarCell::Bool(v) => b.append_value(*v),
                        ScalarCell::Null => b.append_null(),
                        other => return Err(format!("expected Boolean cell, got {other:?}")),
                    }
                }
                Arc::new(b.finish())
            }
            DataType::Int64 => {
                let mut b = Int64Builder::with_capacity(n);
                for r in rows {
                    match &r[col_idx] {
                        ScalarCell::Int64(v) => b.append_value(*v),
                        ScalarCell::Null => b.append_null(),
                        other => return Err(format!("expected Int64 cell, got {other:?}")),
                    }
                }
                Arc::new(b.finish())
            }
            DataType::UInt32 => {
                let mut b = UInt32Builder::with_capacity(n);
                for r in rows {
                    match &r[col_idx] {
                        ScalarCell::UInt32(v) => b.append_value(*v),
                        ScalarCell::Null => b.append_null(),
                        other => return Err(format!("expected UInt32 cell, got {other:?}")),
                    }
                }
                Arc::new(b.finish())
            }
            DataType::UInt64 => {
                let mut b = UInt64Builder::with_capacity(n);
                for r in rows {
                    match &r[col_idx] {
                        ScalarCell::UInt64(v) => b.append_value(*v),
                        ScalarCell::Null => b.append_null(),
                        other => return Err(format!("expected UInt64 cell, got {other:?}")),
                    }
                }
                Arc::new(b.finish())
            }
            DataType::Float64 => {
                let mut b = Float64Builder::with_capacity(n);
                for r in rows {
                    match &r[col_idx] {
                        ScalarCell::Float64(v) => b.append_value(*v),
                        ScalarCell::Null => b.append_null(),
                        other => return Err(format!("expected Float64 cell, got {other:?}")),
                    }
                }
                Arc::new(b.finish())
            }
            DataType::Utf8 => {
                let mut b = StringBuilder::with_capacity(n, n.saturating_mul(16));
                for r in rows {
                    match &r[col_idx] {
                        ScalarCell::Utf8(s) => b.append_value(s),
                        ScalarCell::Null => b.append_null(),
                        other => return Err(format!("expected Utf8 cell, got {other:?}")),
                    }
                }
                Arc::new(b.finish())
            }
            other => return Err(format!("unsupported output Arrow type: {other}")),
        };
        cols.push(arr);
    }
    RecordBatch::try_new(Arc::clone(schema), cols).map_err(|e| e.to_string())
}

fn build_col_map(full_width: usize, proj_map: Option<&[usize]>) -> Vec<Option<usize>> {
    match proj_map {
        None => (0..full_width).map(Some).collect(),
        Some(indices) => {
            let mut map = vec![None; full_width];
            for (pos, &orig) in indices.iter().enumerate() {
                if orig < full_width {
                    map[orig] = Some(pos);
                }
            }
            map
        }
    }
}

fn read_full_row(batch: &RecordBatch, row: usize) -> Result<Vec<ScalarCell>, String> {
    let mut out = Vec::with_capacity(batch.num_columns());
    for col in batch.columns() {
        out.push(ScalarCell::from_array(col, row)?);
    }
    Ok(out)
}

fn estimate_cells_bytes(cells: &[ScalarCell]) -> usize {
    cells
        .len()
        .saturating_mul(std::mem::size_of::<ScalarCell>())
        .saturating_add(
            cells
                .iter()
                .map(ScalarCell::heap_bytes)
                .fold(0usize, usize::saturating_add),
        )
}

fn read_numeric_as_f64(array: &ArrayRef, dt: &DataType, row: usize) -> Result<Option<f64>, String> {
    if array.is_null(row) {
        return Ok(None);
    }
    match dt {
        DataType::Float64 => Ok(Some(
            array
                .as_any()
                .downcast_ref::<Float64Array>()
                .ok_or("Float64 downcast failed")?
                .value(row),
        )),
        DataType::Int64 => Ok(Some(
            array
                .as_any()
                .downcast_ref::<Int64Array>()
                .ok_or("Int64 downcast failed")?
                .value(row) as f64,
        )),
        DataType::UInt32 => Ok(Some(f64::from(
            array
                .as_any()
                .downcast_ref::<UInt32Array>()
                .ok_or("UInt32 downcast failed")?
                .value(row),
        ))),
        DataType::UInt64 => Ok(Some(
            array
                .as_any()
                .downcast_ref::<UInt64Array>()
                .ok_or("UInt64 downcast failed")?
                .value(row) as f64,
        )),
        other => Err(format!("non-numeric quantile type {other}")),
    }
}

fn eval_agg_target(
    target: &AggTarget,
    batch: &RecordBatch,
    col_map: &[Option<usize>],
    row: usize,
) -> Result<ScalarCell, String> {
    match target {
        AggTarget::Column { col_idx, .. } => {
            let pos = col_map[*col_idx].ok_or("missing aggregate column in batch")?;
            ScalarCell::from_array(batch.column(pos), row)
        }
        AggTarget::AttrNum { json_col_idx, key } => {
            let pos = col_map[*json_col_idx].ok_or("missing JSON column in batch")?;
            Ok(
                match extract_attr_num(read_utf8_cell(batch.column(pos), row), key) {
                    Some(v) => ScalarCell::Float64(v),
                    None => ScalarCell::Null,
                },
            )
        }
        AggTarget::AttrStr {
            json_col_idx,
            trace_id_idx,
            key,
            is_correlation,
        } => {
            let pos = col_map[*json_col_idx].ok_or("missing JSON column in batch")?;
            let raw_json = read_utf8_cell(batch.column(pos), row);
            let val = if *is_correlation {
                let tid = trace_id_idx
                    .and_then(|ti| col_map[ti])
                    .and_then(|tp| read_utf8_cell(batch.column(tp), row));
                extract_correlation_id(raw_json, tid)
            } else {
                extract_attr_str(raw_json, key)
            };
            Ok(match val {
                Some(s) => ScalarCell::Utf8(s),
                None => ScalarCell::Null,
            })
        }
    }
}

fn eval_predicates(
    predicates: &[CompiledPredicate],
    batch: &RecordBatch,
    col_map: &[Option<usize>],
    row: usize,
) -> Result<bool, String> {
    for pred in predicates {
        let matched = match pred {
            CompiledPredicate::Column {
                col_idx,
                op,
                target,
            } => {
                let pos = col_map[*col_idx].ok_or("missing predicate column in batch")?;
                let array = batch.column(pos);
                if array.is_null(row) {
                    false
                } else if *op == CompOp::Contains {
                    let PredTarget::Utf8(needle) = target else {
                        return Err("contains target must be UTF-8".into());
                    };
                    let cell = ScalarCell::from_array(array, row)?;
                    cell.to_match_string()
                        .is_some_and(|s| s.contains(needle.as_str()))
                } else {
                    match target {
                        PredTarget::Utf8(rhs) => read_utf8_cell(array, row)
                            .is_some_and(|lhs| compare_ord(lhs.cmp(rhs.as_str()), *op)),
                        PredTarget::Bool(rhs) => {
                            let lhs = array
                                .as_any()
                                .downcast_ref::<BooleanArray>()
                                .ok_or("Boolean downcast failed")?
                                .value(row);
                            match op {
                                CompOp::Eq => lhs == *rhs,
                                CompOp::Ne => lhs != *rhs,
                                _ => false,
                            }
                        }
                        PredTarget::Int64(rhs) => {
                            let lhs = array
                                .as_any()
                                .downcast_ref::<Int64Array>()
                                .ok_or("Int64 downcast failed")?
                                .value(row);
                            compare_ord(lhs.cmp(rhs), *op)
                        }
                        PredTarget::UInt32(rhs) => {
                            let lhs = array
                                .as_any()
                                .downcast_ref::<UInt32Array>()
                                .ok_or("UInt32 downcast failed")?
                                .value(row);
                            compare_ord(lhs.cmp(rhs), *op)
                        }
                        PredTarget::UInt64(rhs) => {
                            let lhs = array
                                .as_any()
                                .downcast_ref::<UInt64Array>()
                                .ok_or("UInt64 downcast failed")?
                                .value(row);
                            compare_ord(lhs.cmp(rhs), *op)
                        }
                        PredTarget::Float64(rhs) => {
                            let lhs = array
                                .as_any()
                                .downcast_ref::<Float64Array>()
                                .ok_or("Float64 downcast failed")?
                                .value(row);
                            compare_f64(lhs, *rhs, *op)
                        }
                    }
                }
            }
            CompiledPredicate::Attr {
                json_col_idx,
                trace_id_idx,
                key,
                is_correlation,
                op,
                target,
            } => {
                let pos = col_map[*json_col_idx].ok_or("missing JSON column in batch")?;
                let raw_json = read_utf8_cell(batch.column(pos), row);
                match target {
                    AttrPredTarget::Num(rhs) => extract_attr_num(raw_json, key)
                        .is_some_and(|lhs| compare_f64(lhs, *rhs, *op)),
                    AttrPredTarget::Str(rhs) => {
                        let lhs = if *is_correlation {
                            let tid = trace_id_idx
                                .and_then(|ti| col_map[ti])
                                .and_then(|tp| read_utf8_cell(batch.column(tp), row));
                            extract_correlation_id(raw_json, tid)
                        } else {
                            extract_attr_str(raw_json, key)
                        };
                        match (lhs, op) {
                            (Some(s), CompOp::Contains) => s.contains(rhs.as_str()),
                            (Some(s), _) => compare_ord(s.as_str().cmp(rhs.as_str()), *op),
                            (None, _) => false,
                        }
                    }
                }
            }
        };
        if !matched {
            return Ok(false);
        }
    }
    Ok(true)
}

fn compare_ord(ord: Ordering, op: CompOp) -> bool {
    match op {
        CompOp::Eq => ord == Ordering::Equal,
        CompOp::Ne => ord != Ordering::Equal,
        CompOp::Gt => ord == Ordering::Greater,
        CompOp::Ge => ord != Ordering::Less,
        CompOp::Lt => ord == Ordering::Less,
        CompOp::Le => ord != Ordering::Greater,
        CompOp::Contains => false,
    }
}

fn compare_f64(lhs: f64, rhs: f64, op: CompOp) -> bool {
    match op {
        CompOp::Eq => lhs == rhs,
        CompOp::Ne => lhs != rhs,
        CompOp::Gt => lhs > rhs,
        CompOp::Ge => lhs >= rhs,
        CompOp::Lt => lhs < rhs,
        CompOp::Le => lhs <= rhs,
        CompOp::Contains => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric_core::MetricPoint;
    use fabric_core::arrow_schemas::metrics_to_record_batch;
    use fabric_core::query_spec::{QueryDomain, UnifiedQuerySpec};
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn hash_cell(c: &ScalarCell) -> u64 {
        let mut h = DefaultHasher::new();
        c.hash(&mut h);
        h.finish()
    }

    #[test]
    fn scalar_cell_nan_eq_ord_hash_consistency_and_min_max_avoid_neg_nan() {
        let neg_nan = ScalarCell::Float64(-f64::NAN);
        let pos_nan = ScalarCell::Float64(f64::NAN);
        let neg_zero = ScalarCell::Float64(-0.0);
        let pos_zero = ScalarCell::Float64(0.0);
        let finite = ScalarCell::Float64(1.0);

        assert_eq!(neg_nan, pos_nan);
        assert_eq!(hash_cell(&neg_nan), hash_cell(&pos_nan));
        assert_eq!(neg_nan.cmp(&pos_nan), Ordering::Equal);
        assert_eq!(neg_zero, pos_zero);
        assert_eq!(hash_cell(&neg_zero), hash_cell(&pos_zero));
        assert_eq!(neg_zero.cmp(&pos_zero), Ordering::Equal);
        // Canonical NaN sorts above finite values (never chosen as MIN over finite numbers).
        assert_eq!(finite.cmp(&neg_nan), Ordering::Less);
        assert_eq!(finite.cmp(&pos_nan), Ordering::Less);

        // End-to-end MIN/MAX aggregation over a batch containing -NaN and finite values.
        let points = vec![
            MetricPoint {
                timestamp_ms: 1,
                name: "m".into(),
                value: 10.0,
                ..Default::default()
            },
            MetricPoint {
                timestamp_ms: 2,
                name: "m".into(),
                value: -f64::NAN,
                ..Default::default()
            },
            MetricPoint {
                timestamp_ms: 3,
                name: "m".into(),
                value: 2.5,
                ..Default::default()
            },
        ];
        let batch = metrics_to_record_batch(&points).unwrap();
        let spec = UnifiedQuerySpec {
            domain: QueryDomain::Metrics,
            agg_specs: vec!["min:value".into(), "max:value".into()],
            ..Default::default()
        };
        let plan = CompiledPlan::compile(&spec, None, false).unwrap();
        let pool = Arc::new(GreedyMemoryPool::new(1024 * 1024));
        let mut exec = ColumnarExecutor::new(plan, false, &pool, 1024 * 1024);
        exec.ingest_batch(&batch, None).unwrap();
        let (_schema, out) = exec.finish().unwrap();
        let min_arr = out[0]
            .column_by_name("min_value")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        let max_arr = out[0]
            .column_by_name("max_value")
            .unwrap()
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        assert_eq!(min_arr.value(0), 2.5);
        assert!(max_arr.value(0).is_nan());
    }

    #[test]
    fn poisoned_quantile_acc_stops_allocating_after_poison() {
        let mut acc = QuantileAcc::new(true);
        assert_eq!(acc.push(f64::NAN), 0);
        for i in 0..500 {
            assert_eq!(acc.push(i as f64), 0);
        }
        assert_eq!(acc.quantile(0.5), None);
        assert_eq!(acc.quantile(0.99), None);
    }

    #[test]
    fn monotonic_string_max_replacement_releases_evicted_bytes_from_pool() {
        let points: Vec<MetricPoint> = (0..64)
            .map(|i| MetricPoint {
                timestamp_ms: i,
                name: format!("k{i:03}_{}", "x".repeat(4096)),
                value: 1.0,
                ..Default::default()
            })
            .collect();
        let batch = metrics_to_record_batch(&points).unwrap();
        let spec = UnifiedQuerySpec {
            domain: QueryDomain::Metrics,
            agg_specs: vec!["max:name".into()],
            ..Default::default()
        };
        let plan = CompiledPlan::compile(&spec, None, false).unwrap();
        // Tight 32 KiB pool: 64 * 4 KiB = 256 KiB cumulative would OOM without net-delta shrinking!
        let pool = Arc::new(GreedyMemoryPool::new(32 * 1024));
        let mut exec = ColumnarExecutor::new(plan, false, &pool, 32 * 1024);
        exec.ingest_batch(&batch, None).unwrap();
        assert!(
            pool.reserved() <= 16 * 1024,
            "pool must reflect only retained max string, got {}",
            pool.reserved()
        );
        let (_schema, out) = exec.finish().unwrap();
        let max_arr = out[0]
            .column_by_name("max_name")
            .unwrap()
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap();
        assert!(max_arr.value(0).starts_with("k063_"));
    }
}

//! Unified Sans-I/O columnar Arrow query engine spanning live state, `HotMetricRing`,
//! and ZSTD date-partitioned Parquet partitions across `metrics`, `logs`,
//! `traces`, `units`, `fs`, and `agents`.

use crate::columnar::ColumnarExecutor;
use crate::columnar_plan::{CompiledPlan, CompiledPredicate};
use crate::memory_pool::{GreedyMemoryPool, MemoryConsumer, MemoryReservation};
use crate::pruning::row_group_may_match;
use arrow::array::{
    Array, ArrayData, ArrayRef, BinaryViewArray, BooleanArray, Float64Array, Int64Array,
    StringArray, StringViewArray, UInt32Array, UInt64Array, make_array,
};
use arrow::compute::cast;
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use arrow::record_batch::{RecordBatch, RecordBatchOptions};
use fabric_arrow::{
    AGENTS_SCHEMA, FS_EVENTS_SCHEMA, LOGS_SCHEMA, METRICS_SCHEMA, TRACES_SCHEMA, UNITS_SCHEMA,
    agents_to_record_batch, estimate_agents_batch_peak_bytes, estimate_fs_churn_batch_peak_bytes,
    estimate_metrics_batch_peak_bytes, estimate_units_batch_peak_bytes, fs_churn_to_record_batch,
    metrics_to_record_batch, retained_record_batch_bytes, units_to_record_batch,
};
pub use fabric_core::query_spec::{
    QueryDomain, UnifiedQuerySpec, build_unified_sql, parse_duration_ms,
};
use fabric_core::{
    HostSnapshot, MetricPoint, SPINDLE_PROVENANCE_COLUMN, SpindleProvenance, StorageLayout,
};
use fabric_store::parquet_guard::{
    ColumnPageScanStats, PINNED_FOOTER_MIN_BYTES, checked_column_byte_range,
    column_peak_decode_fixed_row_bytes, estimate_arrow_schema_bytes,
    estimate_kv_metadata_clone_bytes, inspect_parquet_footer_bounds, read_parquet_footer_slice,
    scan_column_chunk_page_headers, scan_parquet_thrift_footer_slice,
    validate_non_nested_parquet_file_metadata, validate_parquet_metadata_invariants,
    validate_projected_row_group_pages, validate_provenance_compatible_parquet_schema,
};
use fabric_store::{
    MAX_SNAPSHOT_METADATA_BYTES, MAX_SNAPSHOT_PARQUET_FILES, OlapParquetStore, PinnedParquetFile,
    snapshot_partitions_retained_heap_bytes, snapshot_retained_heap_bytes,
    validated_storage_layout,
};
use parquet::arrow::ProjectionMask;
use parquet::arrow::arrow_reader::{ArrowReaderMetadata, ParquetRecordBatchReaderBuilder};
use parquet::arrow::push_decoder::PushBuffers;
use parquet::basic::Type as ParquetPhysicalType;
use parquet::file::metadata::{ParquetMetaDataReader, RowGroupMetaData};
use parquet::file::reader::ChunkReader;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const UNIFIED_POOL_BYTES: usize = 64 * 1024 * 1024;
const MAX_UNIFIED_QUERY_RESULT_BYTES: usize = 32 * 1024 * 1024;
#[cfg(test)]
const UNIFIED_SPILL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SPINDLE_PROVENANCE_BYTES: usize = 4 * 1024;

fn per_row_json_map_overhead(schema: &Schema) -> usize {
    96_usize
        .saturating_add(std::mem::size_of::<serde_json::Value>())
        .saturating_add(
            schema
                .fields()
                .iter()
                .map(|f| f.name().len().saturating_add(128))
                .fold(0_usize, usize::saturating_add),
        )
}

/// Output returned by `execute_unified_query` in both JSON and Arrow forms.
#[derive(Debug, Clone)]
pub struct UnifiedQueryResult {
    pub domain: String,
    pub row_count: usize,
    pub rows: Vec<serde_json::Value>,
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
}

fn is_missing_file_error(err: &str) -> bool {
    err.contains("No such file or directory")
        || err.contains("os error 2")
        || err.contains("NotFound")
        || err.contains("unstable partition snapshot")
        || err.contains("changed concurrently during open")
}

/// Executes a bounded Sans-I/O columnar Arrow query over persisted Parquet + live telemetry.
pub async fn execute_unified_query(
    data_dir: &Path,
    spec: &UnifiedQuerySpec,
    live_metrics: &[MetricPoint],
    live_snapshot: Option<&HostSnapshot>,
) -> Result<UnifiedQueryResult, String> {
    execute_unified_query_sync(data_dir, spec, live_metrics, live_snapshot)
}

/// Synchronous entry point for `execute_unified_query` (zero async runtime dependency).
pub fn execute_unified_query_sync(
    data_dir: &Path,
    spec: &UnifiedQuerySpec,
    live_metrics: &[MetricPoint],
    live_snapshot: Option<&HostSnapshot>,
) -> Result<UnifiedQueryResult, String> {
    let mut last_err = None;
    for attempt in 0..3 {
        match execute_unified_query_once(data_dir, spec, live_metrics, live_snapshot) {
            Ok(res) => return Ok(res),
            Err(err) if attempt < 2 && is_missing_file_error(&err) => {
                last_err = Some(err);
                std::thread::yield_now();
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| "unified query failed".to_owned()))
}

/// Checks exact Spindle row provenance through the same guarded Parquet reader
/// as ordinary queries. The caller must separately validate custody and the
/// committed projection frontier.
pub async fn probe_spindle_projection(
    layout: &StorageLayout,
    domain: QueryDomain,
    timestamp_ms: i64,
    key: &SpindleProvenance,
) -> Result<bool, String> {
    probe_spindle_projection_sync(layout, domain, timestamp_ms, key)
}

/// Synchronous entry point for `probe_spindle_projection` (zero async runtime dependency).
pub fn probe_spindle_projection_sync(
    layout: &StorageLayout,
    domain: QueryDomain,
    timestamp_ms: i64,
    key: &SpindleProvenance,
) -> Result<bool, String> {
    let (domain, schema) = match domain {
        QueryDomain::Metrics => ("metrics", METRICS_SCHEMA.clone()),
        QueryDomain::Logs => ("logs", LOGS_SCHEMA.clone()),
        QueryDomain::Traces => ("traces", TRACES_SCHEMA.clone()),
        _ => return Err("unsupported Spindle projection domain".to_owned()),
    };
    let olap = OlapParquetStore::new(layout.clone());
    let pool = Arc::new(GreedyMemoryPool::new(UNIFIED_POOL_BYTES));
    let budget = Arc::new(SnapshotBudgetGuard::new(
        MemoryConsumer::new("SpindleProjectionSnapshot").register(&pool),
    ));

    for attempt in 0..3 {
        let result = probe_spindle_projection_once(
            &olap,
            domain,
            &schema,
            timestamp_ms,
            key,
            &budget,
            &pool,
        );
        match result {
            Err(err) if attempt < 2 && is_missing_file_error(&err) => {
                std::thread::yield_now();
            }
            result => return result,
        }
    }
    unreachable!("the last attempt always returns")
}

fn probe_spindle_projection_once(
    olap: &OlapParquetStore,
    domain: &str,
    schema: &SchemaRef,
    timestamp_ms: i64,
    key: &SpindleProvenance,
    budget: &Arc<SnapshotBudgetGuard>,
    pool: &Arc<GreedyMemoryPool>,
) -> Result<bool, String> {
    // The collector replaces timestamps rounded down to zero before choosing
    // a partition. Their original Spindle payload cannot identify that day.
    let files = if timestamp_ms > 0 {
        budget.try_resize(MAX_SNAPSHOT_METADATA_BYTES)?;
        olap.snapshot_pinned_parquet_files_for_day(
            domain,
            fabric_store::olap::day_from_ms(timestamp_ms),
            MAX_SNAPSHOT_PARQUET_FILES,
            MAX_SNAPSHOT_METADATA_BYTES,
        )?
    } else {
        discover_bounded_snapshot(olap, domain, None, budget)?
    };
    if files.is_empty() {
        budget.free();
        return Ok(false);
    };
    let partitions = partition_pinned_files(files, 1, Some(budget))?;
    let plan = PinnedParquetExec::try_new_inner(
        Arc::clone(schema),
        partitions,
        None,
        None,
        Some(Arc::clone(budget)),
        true,
    )?;
    let stream = plan.execute(0, pool)?;
    for batch_res in stream {
        let batch = batch_res?;
        let column = batch
            .column_by_name(SPINDLE_PROVENANCE_COLUMN)
            .and_then(|column| column.as_any().downcast_ref::<StringArray>())
            .ok_or("missing Spindle row provenance in guarded batch")?;
        for raw in column.iter().flatten() {
            if raw.len() > MAX_SPINDLE_PROVENANCE_BYTES {
                return Err("Spindle row provenance exceeds its size limit".to_owned());
            }
            let provenance = serde_json::from_str::<SpindleProvenance>(raw)
                .map_err(|err| format!("invalid Spindle row provenance: {err}"))?;
            if provenance == *key {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn execute_unified_query_once(
    data_dir: &Path,
    spec: &UnifiedQuerySpec,
    live_metrics: &[MetricPoint],
    live_snapshot: Option<&HostSnapshot>,
) -> Result<UnifiedQueryResult, String> {
    let layout = validated_storage_layout(data_dir)?;
    fabric_store::validate_non_tmp_path_on_disk(&layout.olap_dir()).map_err(|e| e.to_string())?;
    let _spill_dir = fabric_store::ensure_durable_layout_subdir(&layout, &layout.spill_dir())?;
    let olap = OlapParquetStore::new(layout);

    let pool = Arc::new(GreedyMemoryPool::new(UNIFIED_POOL_BYTES));
    let live_input_res = MemoryConsumer::new("UnifiedQueryLiveInput").register(&pool);
    let snapshot_budget = Arc::new(SnapshotBudgetGuard::new(
        MemoryConsumer::new("UnifiedQuerySnapshot").register(&pool),
    ));

    let (default_order, parquet_files, live_batch, full_schema) = match spec.domain {
        QueryDomain::Metrics => {
            let live_batch = if live_metrics.is_empty() {
                None
            } else {
                let peak_bytes = estimate_metrics_batch_peak_bytes(live_metrics);
                live_input_res.try_resize(peak_bytes)?;
                let batch = metrics_to_record_batch(live_metrics)?;
                live_input_res.try_resize(retained_record_batch_bytes(&batch))?;
                Some(batch)
            };
            let files =
                discover_bounded_snapshot(&olap, "metrics", spec.since_ms, &snapshot_budget)?;
            (
                Some("timestamp_ms DESC"),
                files,
                live_batch,
                METRICS_SCHEMA.clone(),
            )
        }
        QueryDomain::Logs => {
            let files = discover_bounded_snapshot(&olap, "logs", spec.since_ms, &snapshot_budget)?;
            (Some("timestamp_ms DESC"), files, None, LOGS_SCHEMA.clone())
        }
        QueryDomain::Traces => {
            let files =
                discover_bounded_snapshot(&olap, "traces", spec.since_ms, &snapshot_budget)?;
            (
                Some("timestamp_ms DESC"),
                files,
                None,
                TRACES_SCHEMA.clone(),
            )
        }
        QueryDomain::Fs => {
            let live_batch = match live_snapshot.filter(|s| !s.fs_churn.is_empty()) {
                Some(s) => {
                    let peak_bytes = estimate_fs_churn_batch_peak_bytes(&s.fs_churn);
                    live_input_res.try_resize(peak_bytes)?;
                    let batch = fs_churn_to_record_batch(s.timestamp_unix_ms, &s.fs_churn)?;
                    live_input_res.try_resize(retained_record_batch_bytes(&batch))?;
                    Some(batch)
                }
                None => None,
            };
            let files =
                discover_bounded_snapshot(&olap, "fs_events", spec.since_ms, &snapshot_budget)?;
            (
                Some("size_bytes DESC, timestamp_ms DESC"),
                files,
                live_batch,
                FS_EVENTS_SCHEMA.clone(),
            )
        }
        QueryDomain::Units => {
            let batch = match live_snapshot {
                Some(snap) if !snap.units.is_empty() => {
                    let peak_bytes = estimate_units_batch_peak_bytes(&snap.units);
                    live_input_res.try_resize(peak_bytes)?;
                    let batch = units_to_record_batch(&snap.units)?;
                    live_input_res.try_resize(retained_record_batch_bytes(&batch))?;
                    Some(batch)
                }
                _ => None,
            };
            (
                Some("memory_current_bytes DESC, name ASC"),
                Vec::new(),
                batch,
                UNITS_SCHEMA.clone(),
            )
        }
        QueryDomain::Agents => {
            let batch = match live_snapshot {
                Some(snap) if !snap.agents.is_empty() => {
                    let peak_bytes = estimate_agents_batch_peak_bytes(&snap.agents);
                    live_input_res.try_resize(peak_bytes)?;
                    let batch = agents_to_record_batch(&snap.agents)?;
                    live_input_res.try_resize(retained_record_batch_bytes(&batch))?;
                    Some(batch)
                }
                _ => None,
            };
            (
                Some("rss_bytes DESC, session_id ASC"),
                Vec::new(),
                batch,
                AGENTS_SCHEMA.clone(),
            )
        }
    };

    let has_parquet = !parquet_files.is_empty();
    let dedup_union = has_parquet && live_batch.is_some();
    let plan = CompiledPlan::compile(spec, default_order, dedup_union)?;
    let projection = plan.projection.clone();
    let predicates: Arc<[CompiledPredicate]> = plan.predicates.as_slice().into();
    let mut executor =
        ColumnarExecutor::new(plan, dedup_union, &pool, MAX_UNIFIED_QUERY_RESULT_BYTES);

    if has_parquet {
        let partitions = partition_pinned_files(parquet_files, 2, Some(&snapshot_budget))?;
        let part_count = partitions.len();
        let exec = PinnedParquetExec::try_new_with_budget(
            full_schema,
            partitions,
            projection.clone(),
            None,
            Some(Arc::clone(&snapshot_budget)),
        )?
        .with_predicates(predicates);
        for part_idx in 0..part_count {
            if executor.is_saturated() {
                break;
            }
            let stream = exec.execute(part_idx, &pool)?;
            for batch_res in stream {
                let batch = batch_res?;
                executor.ingest_batch(&batch, projection.as_deref())?;
                if executor.is_saturated() {
                    break;
                }
            }
        }
    } else {
        snapshot_budget.free();
    }

    if let Some(batch) = live_batch
        && !executor.is_saturated()
    {
        executor.ingest_batch(&batch, None)?;
    }

    let (schema, batches) = executor.finish()?;
    drop(live_input_res);
    drop(snapshot_budget);
    let rows = batches_to_json_rows_bounded(&batches, MAX_UNIFIED_QUERY_RESULT_BYTES)?;

    Ok(UnifiedQueryResult {
        domain: spec.domain.to_string(),
        row_count: rows.len(),
        rows,
        schema,
        batches,
    })
}

fn normalize_batch_schema(batch: RecordBatch, expected: &SchemaRef) -> Result<RecordBatch, String> {
    if batch.schema().as_ref() == expected.as_ref() {
        return Ok(batch);
    }
    if batch.num_columns() != expected.fields().len() {
        return Err(format!(
            "parquet batch column count {} does not match expected schema width {}",
            batch.num_columns(),
            expected.fields().len()
        ));
    }
    let cols: Vec<ArrayRef> = batch
        .columns()
        .iter()
        .zip(expected.fields().iter())
        .map(|(col, field)| {
            if col.data_type() == field.data_type() {
                Ok(Arc::clone(col))
            } else {
                cast(col.as_ref(), field.data_type()).map_err(|e| e.to_string())
            }
        })
        .collect::<Result<Vec<_>, String>>()?;
    RecordBatch::try_new(Arc::clone(expected), cols).map_err(|e| e.to_string())
}

const PINNED_READER_RESERVATION_BYTES: usize = 16 * 1024;
const PINNED_READ_BATCH_ROWS: usize = 4096;
const PINNED_UNKNOWN_VARLEN_BATCH_ROWS: usize = 64;
const PINNED_UNKNOWN_VARLEN_TARGET_BYTES: usize = 64 * 1024;
const PINNED_TARGET_BATCH_BYTES: usize = 256 * 1024;

fn load_verified_arrow_reader_metadata(
    file: &std::fs::File,
    footer_res: &MemoryReservation,
) -> Result<(u64, usize, ArrowReaderMetadata), String> {
    let (file_len, footer_len) = inspect_parquet_footer_bounds(file)?;
    footer_res.try_resize(footer_len.saturating_add(PINNED_FOOTER_MIN_BYTES))?;
    let footer_bytes = read_parquet_footer_slice(file, file_len, footer_len)?;
    let scan = scan_parquet_thrift_footer_slice(&footer_bytes)?;
    let decoded_ipc_bytes = scan.decoded_arrow_ipc_bytes();
    footer_res.try_resize(
        footer_len
            .saturating_add(decoded_ipc_bytes)
            .saturating_add(PINNED_FOOTER_MIN_BYTES),
    )?;
    let est_arrow_ipc_bytes = scan.validate_arrow_schema_ipc()?;
    footer_res.try_resize(
        footer_len
            .saturating_add(scan.est_pq_meta_bytes())
            .saturating_add(PINNED_FOOTER_MIN_BYTES),
    )?;
    let pq_meta =
        ParquetMetaDataReader::decode_metadata(&footer_bytes).map_err(|e| e.to_string())?;
    drop(footer_bytes);
    validate_non_nested_parquet_file_metadata(&pq_meta)?;
    let kv_clone_bytes = estimate_kv_metadata_clone_bytes(&pq_meta);
    footer_res.try_resize(
        pq_meta
            .memory_size()
            .saturating_add(kv_clone_bytes)
            .saturating_add(decoded_ipc_bytes)
            .saturating_add(est_arrow_ipc_bytes.saturating_mul(2))
            .saturating_add(PINNED_FOOTER_MIN_BYTES),
    )?;
    let reader_meta = ArrowReaderMetadata::try_new(Arc::new(pq_meta), Default::default())
        .map_err(|e| e.to_string())?;
    let retained_footer_bytes = reader_meta
        .metadata()
        .memory_size()
        .saturating_add(estimate_arrow_schema_bytes(reader_meta.schema()))
        .saturating_add(PINNED_FOOTER_MIN_BYTES);
    footer_res.try_resize(retained_footer_bytes)?;
    Ok((file_len, footer_len, reader_meta))
}

fn estimate_row_group_decode_plan(
    rg: &RowGroupMetaData,
    parquet_arrow_schema: &Schema,
    data_section_end: u64,
    mask: &ProjectionMask,
    remaining_limit: Option<usize>,
    output_cols: usize,
    page_scans: Option<&[Option<ColumnPageScanStats>]>,
) -> Result<(usize, usize, usize), String> {
    let raw_rg_rows = rg.num_rows();
    if raw_rg_rows < 0 {
        return Err(format!(
            "invalid negative row-group row count {raw_rg_rows}"
        ));
    }
    let rg_rows = usize::try_from(raw_rg_rows).unwrap_or(usize::MAX);
    let effective_rows = remaining_limit.map_or(rg_rows, |rem| rg_rows.min(rem));
    let mut compressed_chunks_total = 0usize;
    let mut scan_resident_total = 0usize;
    let mut varlen_uncomp_total = 0usize;
    let mut reported_unenc_total = 0usize;
    let mut fixed_row_bytes = 0usize;
    let mut included_leaves = 0usize;

    for col_idx in 0..rg.num_columns() {
        if !mask.leaf_included(col_idx) {
            continue;
        }
        included_leaves = included_leaves.saturating_add(1);
        let col = rg.column(col_idx);
        let num_values = col.num_values();
        if num_values < 0 || num_values != raw_rg_rows {
            return Err(format!(
                "parquet column chunk {col_idx} num_values {num_values} mismatches row group rows {raw_rg_rows}"
            ));
        }
        let raw_comp = col.compressed_size();
        let raw_uncomp = col.uncompressed_size();
        if raw_comp < 0 || raw_uncomp < 0 {
            return Err(format!(
                "parquet column chunk {col_idx} negative byte size (comp={raw_comp}, uncomp={raw_uncomp})"
            ));
        }
        let (_col_start, col_len) = checked_column_byte_range(col, col_idx, data_section_end)?;
        compressed_chunks_total =
            compressed_chunks_total.saturating_add(usize::try_from(col_len).unwrap_or(usize::MAX));
        let unenc_opt = match col.unencoded_byte_array_data_bytes() {
            Some(raw_unenc) if raw_unenc < 0 => {
                return Err(format!(
                    "parquet column chunk {col_idx} negative unencoded byte count {raw_unenc}"
                ));
            }
            Some(raw_unenc) => Some(usize::try_from(raw_unenc).unwrap_or(usize::MAX)),
            None => None,
        };
        let footer_uncomp = usize::try_from(raw_uncomp).unwrap_or(usize::MAX);
        let scan_opt = page_scans.and_then(|scans| scans.get(col_idx).and_then(|s| *s));
        let uncomp = scan_opt.map_or(footer_uncomp, |scan| {
            footer_uncomp.max(scan.effective_payload_bytes())
        });
        scan_resident_total =
            scan_resident_total.saturating_add(scan_opt.map_or(0, |s| s.resident_bytes()));
        let arrow_type = parquet_arrow_schema
            .fields()
            .get(col_idx)
            .map(|f| f.data_type());
        let peak_fixed = column_peak_decode_fixed_row_bytes(
            col.column_type(),
            col.column_descr().type_length(),
            col.column_descr().max_def_level(),
            arrow_type,
        );
        fixed_row_bytes = fixed_row_bytes.saturating_add(peak_fixed);
        if col.column_type() == ParquetPhysicalType::BYTE_ARRAY {
            varlen_uncomp_total = varlen_uncomp_total.saturating_add(uncomp);
            if let Some(unenc) = unenc_opt {
                reported_unenc_total = reported_unenc_total.saturating_add(unenc);
            }
        }
    }

    let max_rows_cap = PINNED_UNKNOWN_VARLEN_TARGET_BYTES
        .checked_div(varlen_uncomp_total)
        .map_or(PINNED_READ_BATCH_ROWS, |rows| {
            rows.clamp(1, PINNED_UNKNOWN_VARLEN_BATCH_ROWS)
        });
    let est_row_bytes = fixed_row_bytes.saturating_add(varlen_uncomp_total).max(1);
    let batch_rows = (PINNED_TARGET_BATCH_BYTES / est_row_bytes)
        .clamp(1, max_rows_cap)
        .min(effective_rows.max(1));
    let decoded_batch_est = if rg_rows == 0 {
        0
    } else {
        let varlen_decoded_est = if batch_rows >= rg_rows {
            batch_rows
                .saturating_mul(varlen_uncomp_total)
                .max(reported_unenc_total)
        } else {
            batch_rows.saturating_mul(varlen_uncomp_total)
        };
        batch_rows
            .saturating_mul(fixed_row_bytes)
            .saturating_add(varlen_decoded_est)
    };
    let cols = output_cols.max(included_leaves).max(1);
    let arrow_overhead = cols
        .saturating_mul(256)
        .saturating_add(batch_rows.saturating_mul(cols).saturating_mul(24));
    let rg_resident_bytes = PINNED_READER_RESERVATION_BYTES
        .saturating_add(compressed_chunks_total)
        .saturating_add(scan_resident_total);
    let rg_decode_budget = rg_resident_bytes
        .saturating_add(decoded_batch_est)
        .saturating_add(arrow_overhead);
    Ok((batch_rows, rg_resident_bytes, rg_decode_budget))
}

fn logical_view_expanded_bytes(col: &ArrayRef) -> Option<usize> {
    let logical_bytes = if let Some(sv) = col.as_any().downcast_ref::<StringViewArray>() {
        (0..sv.len())
            .filter(|&i| !sv.is_null(i))
            .map(|i| sv.value(i).len())
            .fold(0usize, usize::saturating_add)
    } else {
        let bv = col.as_any().downcast_ref::<BinaryViewArray>()?;
        (0..bv.len())
            .filter(|&i| !bv.is_null(i))
            .map(|i| bv.value(i).len())
            .fold(0usize, usize::saturating_add)
    };
    Some(
        logical_bytes
            .saturating_add(col.len().saturating_add(1).saturating_mul(16))
            .saturating_add(64)
            .saturating_add(col.get_array_memory_size()),
    )
}

fn max_dictionary_values_bytes(data: &ArrayData) -> Option<usize> {
    let mut max_vals = match data.data_type() {
        DataType::Dictionary(_, _) => data.child_data().first().map(|c| {
            let arr = make_array(c.clone());
            let mut size = arr.get_array_memory_size();
            if let Some(sv) = arr.as_any().downcast_ref::<StringViewArray>() {
                size = size.max(
                    sv.iter()
                        .flatten()
                        .map(|s| s.len().saturating_add(32))
                        .max()
                        .unwrap_or(0),
                );
            } else if let Some(bv) = arr.as_any().downcast_ref::<BinaryViewArray>() {
                size = size.max(
                    bv.iter()
                        .flatten()
                        .map(|s| s.len().saturating_add(32))
                        .max()
                        .unwrap_or(0),
                );
            }
            size
        }),
        _ => None,
    };
    for child in data.child_data() {
        if let Some(child_max) = max_dictionary_values_bytes(child) {
            max_vals = Some(max_vals.map_or(child_max, |m| m.max(child_max)));
        }
    }
    max_vals
}

fn estimate_array_cast_bytes(col: &ArrayRef, target_type: &DataType) -> usize {
    if col.data_type() == target_type {
        return 0;
    }
    let mut worst = col
        .get_array_memory_size()
        .saturating_mul(2)
        .saturating_add(col.len().saturating_mul(32));
    if let Some(view_expanded) = logical_view_expanded_bytes(col) {
        worst = worst.max(view_expanded);
    }
    if let Some(dict_vals_bytes) = max_dictionary_values_bytes(&col.to_data()) {
        worst = worst.max(
            col.len()
                .saturating_mul(dict_vals_bytes.max(32))
                .saturating_add(col.len().saturating_mul(16))
                .saturating_add(col.get_array_memory_size()),
        );
    }
    worst
}

fn estimate_projection_cast_bytes(
    raw: &RecordBatch,
    unique_roots: &[usize],
    projection_indices: &[usize],
    projected_schema: &SchemaRef,
) -> Result<usize, String> {
    if raw.num_columns() != unique_roots.len() {
        return Err(format!(
            "projected parquet batch column count {} does not match expected mask width {}",
            raw.num_columns(),
            unique_roots.len()
        ));
    }
    if unique_roots == projection_indices && raw.schema().as_ref() == projected_schema.as_ref() {
        return Ok(0);
    }
    let mut extra = 0usize;
    for (out_pos, orig_root) in projection_indices.iter().enumerate() {
        let raw_pos = unique_roots.binary_search(orig_root).map_err(|_| {
            format!("projected root column {orig_root} missing from Parquet projection mask")
        })?;
        let col = raw.column(raw_pos);
        let target_type = projected_schema.field(out_pos).data_type();
        extra = extra.saturating_add(estimate_array_cast_bytes(col, target_type));
    }
    Ok(extra)
}

fn estimate_normalize_cast_bytes(
    batch: &RecordBatch,
    expected: &SchemaRef,
) -> Result<usize, String> {
    if batch.schema().as_ref() == expected.as_ref() {
        return Ok(0);
    }
    if batch.num_columns() != expected.fields().len() {
        return Err(format!(
            "parquet batch column count {} does not match expected schema width {}",
            batch.num_columns(),
            expected.fields().len()
        ));
    }
    let mut extra = 0usize;
    for (col, field) in batch.columns().iter().zip(expected.fields().iter()) {
        extra = extra.saturating_add(estimate_array_cast_bytes(col, field.data_type()));
    }
    Ok(extra)
}

fn build_projected_batch(
    raw: RecordBatch,
    unique_roots: &[usize],
    projection_indices: &[usize],
    projected_schema: &SchemaRef,
) -> Result<RecordBatch, String> {
    if raw.num_columns() != unique_roots.len() {
        return Err(format!(
            "projected parquet batch column count {} does not match expected mask width {}",
            raw.num_columns(),
            unique_roots.len()
        ));
    }
    if unique_roots == projection_indices && raw.schema().as_ref() == projected_schema.as_ref() {
        return Ok(raw);
    }
    let mut cols = Vec::with_capacity(projection_indices.len());
    for (out_pos, orig_root) in projection_indices.iter().enumerate() {
        let raw_pos = unique_roots.binary_search(orig_root).map_err(|_| {
            format!("projected root column {orig_root} missing from Parquet projection mask")
        })?;
        let col = raw.column(raw_pos);
        let target_type = projected_schema.field(out_pos).data_type();
        if col.data_type() == target_type {
            cols.push(Arc::clone(col));
        } else {
            cols.push(cast(col.as_ref(), target_type).map_err(|e| e.to_string())?);
        }
    }
    RecordBatch::try_new(Arc::clone(projected_schema), cols).map_err(|e| e.to_string())
}

#[derive(Debug)]
struct SnapshotBudgetGuard {
    reservation: Mutex<MemoryReservation>,
}

impl SnapshotBudgetGuard {
    fn new(reservation: MemoryReservation) -> Self {
        Self {
            reservation: Mutex::new(reservation),
        }
    }

    fn try_resize(&self, bytes: usize) -> Result<(), String> {
        let guard = self
            .reservation
            .lock()
            .map_err(|_| "UnifiedQuerySnapshot budget mutex poisoned".to_owned())?;
        guard.try_resize(bytes)
    }

    fn free(&self) {
        if let Ok(guard) = self.reservation.lock() {
            guard.free();
        }
    }
}

/// Bounded synchronous batch stream produced by `PinnedParquetExec::execute`.
///
/// Retains the memory reservation of every queued batch until consumed or dropped,
/// and signals producer cancellation immediately on drop.
struct PinnedBatchStream {
    rx: std::sync::mpsc::Receiver<Result<(RecordBatch, MemoryReservation), String>>,
    cancelled: Arc<AtomicBool>,
}

impl Iterator for PinnedBatchStream {
    type Item = Result<RecordBatch, String>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.rx.recv() {
            Ok(Ok((batch, batch_res))) => {
                drop(batch_res);
                Some(Ok(batch))
            }
            Ok(Err(err)) => Some(Err(err)),
            Err(_) => None,
        }
    }
}

impl Drop for PinnedBatchStream {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Debug, Clone)]
struct PinnedParquetExec {
    full_schema: SchemaRef,
    projected_schema: SchemaRef,
    projection: Option<Vec<usize>>,
    partitions: Arc<[Arc<[PinnedParquetFile]>]>,
    limit: Option<usize>,
    /// Filters used only to skip row groups; surviving rows still need evaluation.
    predicates: Arc<[CompiledPredicate]>,
    snapshot_budget: Option<Arc<SnapshotBudgetGuard>>,
    spindle_probe: bool,
    #[cfg(test)]
    producer_probe: Option<Arc<ProducerProbe>>,
}

#[cfg(test)]
#[derive(Debug)]
struct ProducerProbe {
    reached: std::sync::mpsc::SyncSender<()>,
    resume: Mutex<std::sync::mpsc::Receiver<()>>,
    exited: std::sync::mpsc::SyncSender<()>,
    batches: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
struct ProducerExit(Option<Arc<ProducerProbe>>);
#[cfg(test)]
impl Drop for ProducerExit {
    fn drop(&mut self) {
        if let Some(probe) = &self.0 {
            let _ = probe.exited.try_send(());
        }
    }
}

impl PinnedParquetExec {
    #[cfg(test)]
    fn try_new(
        full_schema: SchemaRef,
        partitions: Arc<[Arc<[PinnedParquetFile]>]>,
        projection: Option<Vec<usize>>,
        limit: Option<usize>,
    ) -> Result<Self, String> {
        Self::try_new_with_budget(full_schema, partitions, projection, limit, None)
    }

    fn try_new_with_budget(
        full_schema: SchemaRef,
        partitions: Arc<[Arc<[PinnedParquetFile]>]>,
        projection: Option<Vec<usize>>,
        limit: Option<usize>,
        snapshot_budget: Option<Arc<SnapshotBudgetGuard>>,
    ) -> Result<Self, String> {
        Self::try_new_inner(
            full_schema,
            partitions,
            projection,
            limit,
            snapshot_budget,
            false,
        )
    }

    fn try_new_inner(
        full_schema: SchemaRef,
        partitions: Arc<[Arc<[PinnedParquetFile]>]>,
        projection: Option<Vec<usize>>,
        limit: Option<usize>,
        snapshot_budget: Option<Arc<SnapshotBudgetGuard>>,
        spindle_probe: bool,
    ) -> Result<Self, String> {
        let projected_schema = match projection.as_ref() {
            Some(indices) => Arc::new(full_schema.project(indices).map_err(|e| e.to_string())?),
            None if spindle_probe => {
                let mut fields = full_schema.fields().to_vec();
                fields.push(Arc::new(Field::new(
                    SPINDLE_PROVENANCE_COLUMN,
                    DataType::Utf8,
                    true,
                )));
                Arc::new(Schema::new_with_metadata(
                    fields,
                    full_schema.metadata().clone(),
                ))
            }
            None => Arc::clone(&full_schema),
        };
        Ok(Self {
            full_schema,
            projected_schema,
            projection,
            partitions,
            limit,
            predicates: Arc::new([]),
            snapshot_budget,
            spindle_probe,
            #[cfg(test)]
            producer_probe: None,
        })
    }

    fn with_predicates(mut self, predicates: Arc<[CompiledPredicate]>) -> Self {
        self.predicates = predicates;
        self
    }

    fn execute(
        &self,
        partition: usize,
        pool: &Arc<GreedyMemoryPool>,
    ) -> Result<PinnedBatchStream, String> {
        let Some(files) = self.partitions.get(partition).map(Arc::clone) else {
            return Err(format!(
                "PinnedParquetExec partition {partition} out of range ({})",
                self.partitions.len()
            ));
        };
        let full_schema = Arc::clone(&self.full_schema);
        let projected_schema = Arc::clone(&self.projected_schema);
        let projection = self.projection.clone();
        let limit = self.limit;
        let predicates = Arc::clone(&self.predicates);
        let snapshot_budget = self.snapshot_budget.clone();
        let spindle_probe = self.spindle_probe;
        #[cfg(test)]
        let producer_probe = self.producer_probe.clone();

        let (raw_tx, raw_rx) =
            std::sync::mpsc::sync_channel::<Result<(RecordBatch, MemoryReservation), String>>(2);
        let cancelled = Arc::new(AtomicBool::new(false));
        let producer_cancelled = Arc::clone(&cancelled);
        let footer_res =
            MemoryConsumer::new(format!("PinnedParquetFooter[{partition}]")).register(pool);
        let decode_res =
            MemoryConsumer::new(format!("PinnedParquetDecode[{partition}]")).register(pool);

        std::thread::spawn(move || {
            #[cfg(test)]
            let _producer_exit = ProducerExit(producer_probe.clone());
            let _snapshot_budget = snapshot_budget;
            let run = (|| -> Result<(), String> {
                let mut remaining_limit = limit;

                for pinned in files.iter() {
                    if remaining_limit == Some(0) || producer_cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let file = pinned.open_verified()?;
                    let (file_len, footer_len, reader_meta) =
                        load_verified_arrow_reader_metadata(&file, &footer_res)?;
                    let has_provenance =
                        validate_provenance_compatible_parquet_schema(&reader_meta, &full_schema)?;
                    validate_parquet_metadata_invariants(&reader_meta, file_len, footer_len)?;
                    if spindle_probe && !has_provenance {
                        drop(reader_meta);
                        footer_res.free();
                        continue;
                    }
                    let data_section_end = file_len
                        .checked_sub(8_u64.saturating_add(footer_len as u64))
                        .ok_or_else(|| "invalid parquet footer offset bounds".to_owned())?;

                    if let Some(indices) = projection.as_ref()
                        && indices.is_empty()
                    {
                        let raw_rows = reader_meta.metadata().file_metadata().num_rows();
                        let mut file_rows = usize::try_from(raw_rows).map_err(|_| {
                            format!("parquet file num_rows {raw_rows} invalid for empty projection")
                        })?;
                        if let Some(rem) = remaining_limit.as_mut() {
                            file_rows = file_rows.min(*rem);
                            *rem = rem.saturating_sub(file_rows);
                        }
                        while file_rows > 0 {
                            if producer_cancelled.load(Ordering::Acquire) {
                                decode_res.free();
                                footer_res.free();
                                return Ok(());
                            }
                            let chunk = file_rows.min(PINNED_READ_BATCH_ROWS);
                            file_rows -= chunk;
                            let batch = RecordBatch::try_new_with_options(
                                Arc::clone(&projected_schema),
                                Vec::new(),
                                &RecordBatchOptions::new().with_row_count(Some(chunk)),
                            )
                            .map_err(|e| e.to_string())?;
                            let batch_bytes = batch.get_array_memory_size();
                            decode_res.try_resize(batch_bytes)?;
                            let batch_res = decode_res.split(batch_bytes);
                            if raw_tx.send(Ok((batch, batch_res))).is_err() {
                                decode_res.free();
                                footer_res.free();
                                return Ok(());
                            }
                        }
                        drop(reader_meta);
                        footer_res.free();
                        decode_res.free();
                        continue;
                    }

                    let (unique_roots, mask) = match projection.as_ref() {
                        Some(indices) => {
                            let mut unique_roots = indices.clone();
                            unique_roots.sort_unstable();
                            unique_roots.dedup();
                            let mask = ProjectionMask::roots(
                                reader_meta.metadata().file_metadata().schema_descr(),
                                unique_roots.iter().copied(),
                            );
                            (Some(unique_roots), mask)
                        }
                        None if has_provenance && !spindle_probe => (
                            None,
                            ProjectionMask::roots(
                                reader_meta.metadata().file_metadata().schema_descr(),
                                0..full_schema.fields().len(),
                            ),
                        ),
                        None => (None, ProjectionMask::all()),
                    };

                    let num_row_groups = reader_meta.metadata().num_row_groups();
                    for rg_idx in 0..num_row_groups {
                        if remaining_limit == Some(0) || producer_cancelled.load(Ordering::Acquire)
                        {
                            break;
                        }
                        let rg = reader_meta.metadata().row_group(rg_idx);
                        let rg_rows = usize::try_from(rg.num_rows()).map_err(|_| {
                            format!("row group {rg_idx} invalid num_rows {}", rg.num_rows())
                        })?;
                        if rg_rows == 0 || !row_group_may_match(rg, &predicates) {
                            continue;
                        }
                        let mut rg_rows_remaining =
                            remaining_limit.map_or(rg_rows, |rem| rg_rows.min(rem));
                        let (_, _, pre_rg_budget) = estimate_row_group_decode_plan(
                            rg,
                            reader_meta.schema(),
                            data_section_end,
                            &mask,
                            remaining_limit,
                            projected_schema.fields().len(),
                            None,
                        )?;
                        decode_res.try_resize(pre_rg_budget)?;
                        let cur_len = file.metadata().map_err(|e| e.to_string())?.len();
                        if cur_len != file_len {
                            return Err(format!(
                                "parquet file {} changed length concurrently during query ({cur_len} != {file_len})",
                                pinned.display_path().display()
                            ));
                        }

                        let mut rg_buffers = PushBuffers::new(file_len);
                        let mut col_scans = vec![None; rg.num_columns()];
                        for (col_idx, slot) in col_scans.iter_mut().enumerate() {
                            if !mask.leaf_included(col_idx) {
                                continue;
                            }
                            let col = rg.column(col_idx);
                            let (col_start, col_len) =
                                checked_column_byte_range(col, col_idx, data_section_end)?;
                            let col_len_usize = usize::try_from(col_len).map_err(|_| {
                                format!("column {col_idx} compressed length overflows usize")
                            })?;
                            let col_bytes = <std::fs::File as ChunkReader>::get_bytes(
                                &file,
                                col_start,
                                col_len_usize,
                            )
                            .map_err(|e| e.to_string())?;
                            if col_bytes.len() != col_len_usize {
                                return Err(format!(
                                    "short read buffering parquet column {col_idx} in row group {rg_idx}"
                                ));
                            }
                            let scan = scan_column_chunk_page_headers(
                                &mut std::io::Cursor::new(&col_bytes),
                                0,
                                col_len,
                                col.column_type(),
                                col.column_descr().type_length(),
                                col.column_descr().max_def_level(),
                                rg_rows,
                            )?;
                            rg_buffers.push_range(col_start..(col_start + col_len), col_bytes);
                            *slot = Some(scan);
                        }
                        let (batch_rows, rg_resident_bytes, rg_decode_budget) =
                            estimate_row_group_decode_plan(
                                rg,
                                reader_meta.schema(),
                                data_section_end,
                                &mask,
                                remaining_limit,
                                projected_schema.fields().len(),
                                Some(&col_scans),
                            )?;
                        decode_res.try_resize(rg_decode_budget)?;
                        let rg_arc = Arc::new(rg_buffers);
                        validate_projected_row_group_pages(&rg_arc, &reader_meta, rg_idx, &mask)?;
                        let immutable_rg = Arc::try_unwrap(rg_arc).unwrap_or_else(|a| (*a).clone());
                        let mut pb = ParquetRecordBatchReaderBuilder::new_with_metadata(
                            immutable_rg,
                            reader_meta.clone(),
                        )
                        .with_row_groups(vec![rg_idx])
                        .with_projection(mask.clone())
                        .with_batch_size(batch_rows);
                        if let Some(rem) = remaining_limit {
                            pb = pb.with_limit(rem);
                        }
                        let mut reader = pb.build().map_err(|e| e.to_string())?;
                        loop {
                            if rg_rows_remaining == 0
                                || remaining_limit == Some(0)
                                || producer_cancelled.load(Ordering::Acquire)
                            {
                                break;
                            }
                            decode_res.try_resize(rg_decode_budget)?;
                            let Some(batch_res) = reader.next() else {
                                break;
                            };
                            let raw = batch_res.map_err(|e| e.to_string())?;
                            let raw_bytes = raw.get_array_memory_size();
                            let extra_cast_bytes =
                                match (projection.as_ref(), unique_roots.as_ref()) {
                                    (Some(indices), Some(roots)) => estimate_projection_cast_bytes(
                                        &raw,
                                        roots,
                                        indices,
                                        &projected_schema,
                                    )?,
                                    _ => estimate_normalize_cast_bytes(&raw, &projected_schema)?,
                                };
                            decode_res.try_resize(
                                rg_resident_bytes
                                    .saturating_add(raw_bytes)
                                    .saturating_add(extra_cast_bytes),
                            )?;
                            let out_batch = match (projection.as_ref(), unique_roots.as_ref()) {
                                (Some(indices), Some(roots)) => {
                                    build_projected_batch(raw, roots, indices, &projected_schema)?
                                }
                                _ => normalize_batch_schema(raw, &projected_schema)?,
                            };
                            let produced_rows = out_batch.num_rows();
                            rg_rows_remaining = rg_rows_remaining.saturating_sub(produced_rows);
                            if let Some(rem) = remaining_limit.as_mut() {
                                *rem = rem.saturating_sub(produced_rows);
                            }
                            let out_bytes = out_batch.get_array_memory_size();
                            decode_res.try_resize(rg_resident_bytes.saturating_add(out_bytes))?;
                            let batch_res = decode_res.split(out_bytes);
                            #[cfg(test)]
                            if let Some(probe) = &producer_probe
                                && probe
                                    .batches
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                                    == 2
                            {
                                let _ = probe.reached.try_send(());
                                if let Ok(resume) = probe.resume.lock() {
                                    let _ = resume.recv_timeout(std::time::Duration::from_secs(10));
                                }
                            }
                            if raw_tx.send(Ok((out_batch, batch_res))).is_err() {
                                decode_res.free();
                                footer_res.free();
                                return Ok(());
                            }
                        }
                    }
                    drop(reader_meta);
                    footer_res.free();
                    decode_res.free();
                }
                decode_res.free();
                footer_res.free();
                Ok(())
            })();
            if let Err(err) = run {
                decode_res.free();
                footer_res.free();
                let _ = raw_tx.send(Err(err));
            }
        });

        Ok(PinnedBatchStream {
            rx: raw_rx,
            cancelled,
        })
    }
}

fn discover_bounded_snapshot(
    olap: &OlapParquetStore,
    domain: &str,
    since_ms: Option<i64>,
    snapshot_budget: &Arc<SnapshotBudgetGuard>,
) -> Result<Vec<PinnedParquetFile>, String> {
    snapshot_budget.try_resize(MAX_SNAPSHOT_METADATA_BYTES)?;
    match olap.snapshot_pinned_parquet_files_bounded(
        domain,
        since_ms,
        MAX_SNAPSHOT_PARQUET_FILES,
        MAX_SNAPSHOT_METADATA_BYTES,
    ) {
        Ok(files) => Ok(files),
        Err(err) => {
            snapshot_budget.free();
            Err(err)
        }
    }
}

type PinnedParquetPartitions = Arc<[Arc<[PinnedParquetFile]>]>;

fn partition_pinned_files(
    files: Vec<PinnedParquetFile>,
    target_partitions: usize,
    snapshot_budget: Option<&Arc<SnapshotBudgetGuard>>,
) -> Result<PinnedParquetPartitions, String> {
    let mid = files.len().div_ceil(target_partitions).max(1);
    let num_chunks = files.len().div_ceil(mid);
    if let Some(budget) = snapshot_budget {
        let retained_files_bytes = snapshot_retained_heap_bytes(&files);
        let conversion_peak_bytes = retained_files_bytes
            .saturating_add(
                files
                    .capacity()
                    .saturating_mul(std::mem::size_of::<PinnedParquetFile>()),
            )
            .saturating_add(
                files
                    .len()
                    .saturating_mul(std::mem::size_of::<PinnedParquetFile>()),
            )
            .saturating_add(
                num_chunks.saturating_mul(std::mem::size_of::<Arc<[PinnedParquetFile]>>() + 16),
            )
            .saturating_add(16);
        if let Err(err) = budget.try_resize(conversion_peak_bytes.max(MAX_SNAPSHOT_METADATA_BYTES))
        {
            budget.free();
            return Err(err);
        }
    }
    let mut partitions_vec = Vec::with_capacity(num_chunks);
    let mut iter = files.into_iter();
    while iter.len() > 0 {
        let chunk: Arc<[PinnedParquetFile]> = iter.by_ref().take(mid).collect();
        partitions_vec.push(chunk);
    }
    let partitions: Arc<[Arc<[PinnedParquetFile]>]> = Arc::from(partitions_vec);
    drop(iter);
    if let Some(budget) = snapshot_budget {
        let retained_bytes = snapshot_partitions_retained_heap_bytes(&partitions);
        if let Err(err) = budget.try_resize(retained_bytes) {
            budget.free();
            return Err(err);
        }
    }
    Ok(partitions)
}

#[cfg(test)]
fn batches_to_json_rows(batches: &[RecordBatch]) -> Result<Vec<serde_json::Value>, String> {
    batches_to_json_rows_bounded(batches, MAX_UNIFIED_QUERY_RESULT_BYTES)
}

fn batches_to_json_rows_bounded(
    batches: &[RecordBatch],
    max_bytes: usize,
) -> Result<Vec<serde_json::Value>, String> {
    let mut used_bytes = 0_usize;
    let mut total_rows = 0_usize;
    for batch in batches {
        let arrow_bytes = batch.get_array_memory_size();
        let batch_overhead = if batch.num_rows() == 0 {
            0
        } else {
            256_usize.saturating_add(batch.num_columns().saturating_mul(128))
        };
        used_bytes = used_bytes
            .checked_add(arrow_bytes)
            .and_then(|u| u.checked_add(batch_overhead))
            .filter(|&u| u <= max_bytes)
            .ok_or_else(|| {
                format!("unified query result exceeds maximum retained budget ({max_bytes} bytes)")
            })?;
        total_rows = total_rows.checked_add(batch.num_rows()).ok_or_else(|| {
            format!("unified query result row count overflows ({max_bytes} bytes)")
        })?;
    }
    let vec_header = total_rows.saturating_mul(std::mem::size_of::<serde_json::Value>());
    used_bytes = used_bytes
        .checked_add(vec_header)
        .filter(|&u| u <= max_bytes)
        .ok_or_else(|| {
            format!("unified query result exceeds maximum retained budget ({max_bytes} bytes)")
        })?;

    let mut rows = Vec::with_capacity(total_rows);
    for batch in batches {
        let row_base = per_row_json_map_overhead(batch.schema().as_ref());
        for row_idx in 0..batch.num_rows() {
            used_bytes = used_bytes
                .checked_add(row_base)
                .filter(|&u| u <= max_bytes)
                .ok_or_else(|| {
                    format!(
                        "unified query result exceeds maximum retained budget ({max_bytes} bytes)"
                    )
                })?;
            let mut obj = serde_json::Map::with_capacity(batch.num_columns());
            for (field, array) in batch.schema().fields().iter().zip(batch.columns()) {
                let val = if array.is_null(row_idx) {
                    serde_json::Value::Null
                } else {
                    match array.data_type() {
                        DataType::Utf8 => {
                            let s = array
                                .as_any()
                                .downcast_ref::<StringArray>()
                                .ok_or("Utf8 downcast failed")?
                                .value(row_idx);
                            used_bytes = used_bytes
                                .checked_add(s.len())
                                .filter(|&u| u <= max_bytes)
                                .ok_or_else(|| {
                                    format!(
                                        "unified query result exceeds maximum retained budget ({max_bytes} bytes)"
                                    )
                                })?;
                            serde_json::Value::String(s.to_owned())
                        }
                        DataType::Utf8View => {
                            let s = array
                                .as_any()
                                .downcast_ref::<StringViewArray>()
                                .ok_or("Utf8View downcast failed")?
                                .value(row_idx);
                            used_bytes = used_bytes
                                .checked_add(s.len())
                                .filter(|&u| u <= max_bytes)
                                .ok_or_else(|| {
                                    format!(
                                        "unified query result exceeds maximum retained budget ({max_bytes} bytes)"
                                    )
                                })?;
                            serde_json::Value::String(s.to_owned())
                        }
                        DataType::Int64 => serde_json::json!(
                            array
                                .as_any()
                                .downcast_ref::<Int64Array>()
                                .ok_or("Int64 downcast failed")?
                                .value(row_idx)
                        ),
                        DataType::UInt64 => serde_json::json!(
                            array
                                .as_any()
                                .downcast_ref::<UInt64Array>()
                                .ok_or("UInt64 downcast failed")?
                                .value(row_idx)
                        ),
                        DataType::UInt32 => serde_json::json!(
                            array
                                .as_any()
                                .downcast_ref::<UInt32Array>()
                                .ok_or("UInt32 downcast failed")?
                                .value(row_idx)
                        ),
                        DataType::Float64 => serde_json::json!(
                            array
                                .as_any()
                                .downcast_ref::<Float64Array>()
                                .ok_or("Float64 downcast failed")?
                                .value(row_idx)
                        ),
                        DataType::Boolean => serde_json::Value::Bool(
                            array
                                .as_any()
                                .downcast_ref::<BooleanArray>()
                                .ok_or("Boolean downcast failed")?
                                .value(row_idx),
                        ),
                        other => return Err(format!("unsupported Arrow column type: {other}")),
                    }
                };
                obj.insert(field.name().clone(), val);
            }
            rows.push(serde_json::Value::Object(obj));
        }
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "unified_tests.rs"]
mod tests;

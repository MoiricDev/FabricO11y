//! Row-group pruning from Parquet footer statistics.
//!
//! Pruning only proves absence. Missing, deprecated, or mistyped statistics keep the row group, and
//! every surviving row is still checked by the executor's own predicate evaluation.

use crate::columnar_plan::{CompOp, CompiledPredicate, PredTarget};
use parquet::file::metadata::RowGroupMetaData;
use parquet::file::statistics::Statistics;

/// Returns `false` only when statistics prove that no row in `row_group` satisfies `predicates`.
pub(crate) fn row_group_may_match(
    row_group: &RowGroupMetaData,
    predicates: &[CompiledPredicate],
) -> bool {
    predicates.iter().all(|predicate| match predicate {
        // Domain schemas are flat and validated against the file, so a schema index is a leaf index.
        CompiledPredicate::Column {
            col_idx,
            op,
            target,
        } if *col_idx < row_group.num_columns() => row_group
            .column(*col_idx)
            .statistics()
            .is_none_or(|stats| column_may_match(stats, *op, target)),
        _ => true,
    })
}

fn column_may_match(stats: &Statistics, op: CompOp, target: &PredTarget) -> bool {
    // Deprecated bounds used signed ordering for every type.
    if stats.is_min_max_deprecated() {
        return true;
    }
    match (stats, target) {
        (Statistics::Int64(s), PredTarget::Int64(rhs)) => {
            range_may_match(s.min_opt(), s.max_opt(), op, rhs)
        }
        // Parquet stores unsigned integers in the signed physical type of the same width.
        (Statistics::Int64(s), PredTarget::UInt64(rhs)) => {
            let bound = |v: Option<&i64>| v.map(|v| v.cast_unsigned());
            range_may_match(
                bound(s.min_opt()).as_ref(),
                bound(s.max_opt()).as_ref(),
                op,
                rhs,
            )
        }
        (Statistics::Int32(s), PredTarget::UInt32(rhs)) => {
            let bound = |v: Option<&i32>| v.map(|v| v.cast_unsigned());
            range_may_match(
                bound(s.min_opt()).as_ref(),
                bound(s.max_opt()).as_ref(),
                op,
                rhs,
            )
        }
        // NaN never satisfies an ordered comparison, and writers leave it out of the bounds.
        (Statistics::Double(s), PredTarget::Float64(rhs)) => {
            range_may_match(s.min_opt(), s.max_opt(), op, rhs)
        }
        // Truncated string bounds remain valid outer bounds.
        (Statistics::ByteArray(s), PredTarget::Utf8(rhs)) => range_may_match(
            s.min_opt().map(|v| v.data()),
            s.max_opt().map(|v| v.data()),
            op,
            rhs.as_bytes(),
        ),
        _ => true,
    }
}

fn range_may_match<T: PartialOrd + ?Sized>(
    min: Option<&T>,
    max: Option<&T>,
    op: CompOp,
    rhs: &T,
) -> bool {
    let min_ok = |test: fn(&T, &T) -> bool| min.is_none_or(|min| test(min, rhs));
    let max_ok = |test: fn(&T, &T) -> bool| max.is_none_or(|max| test(max, rhs));
    match op {
        CompOp::Eq => min_ok(T::le) && max_ok(T::ge),
        CompOp::Gt => max_ok(T::gt),
        CompOp::Ge => max_ok(T::ge),
        CompOp::Lt => min_ok(T::lt),
        CompOp::Le => min_ok(T::le),
        CompOp::Ne | CompOp::Contains => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{ArrayRef, Float64Array, Int64Array, StringArray, UInt32Array, UInt64Array};
    use arrow::record_batch::RecordBatch;
    use parquet::arrow::ArrowWriter;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use parquet::file::metadata::ParquetMetaData;
    use parquet::file::properties::{EnabledStatistics, WriterProperties};
    use std::sync::Arc;

    /// Two row groups: `[10, 20]` and `[u32::MAX - 1, u32::MAX]`-style high values.
    fn metadata(statistics: EnabledStatistics) -> Arc<ParquetMetaData> {
        let columns: Vec<(&str, ArrayRef)> = vec![
            ("i64", Arc::new(Int64Array::from(vec![-5, 20, 100, 200]))),
            (
                "u32",
                Arc::new(UInt32Array::from(vec![10, 20, u32::MAX - 1, u32::MAX])),
            ),
            (
                "u64",
                Arc::new(UInt64Array::from(vec![10, 20, u64::MAX - 1, u64::MAX])),
            ),
            (
                "f64",
                Arc::new(Float64Array::from(vec![-0.0, f64::NAN, 5.0, 6.0])),
            ),
            (
                "text",
                Arc::new(StringArray::from(vec!["a", "b", "y", "é"])),
            ),
        ];
        let batch = RecordBatch::try_from_iter(columns).unwrap();
        let props = WriterProperties::builder()
            .set_max_row_group_row_count(Some(2))
            .set_statistics_enabled(statistics)
            .build();
        let mut writer = ArrowWriter::try_new(Vec::new(), batch.schema(), Some(props)).unwrap();
        writer.write(&batch).unwrap();
        let bytes = bytes::Bytes::from(writer.into_inner().unwrap());
        Arc::clone(
            ParquetRecordBatchReaderBuilder::try_new(bytes)
                .unwrap()
                .metadata(),
        )
    }

    fn matches(
        meta: &ParquetMetaData,
        col_idx: usize,
        op: CompOp,
        target: PredTarget,
    ) -> [bool; 2] {
        let predicates = [CompiledPredicate::Column {
            col_idx,
            op,
            target,
        }];
        [0, 1].map(|rg| row_group_may_match(meta.row_group(rg), &predicates))
    }

    #[test]
    fn statistics_prune_each_supported_type_and_operator() {
        use CompOp::{Contains, Eq, Ge, Gt, Le, Lt, Ne};
        use PredTarget::{Float64, Int64, UInt32, UInt64, Utf8};
        let meta = metadata(EnabledStatistics::Page);
        for (col, op, target, expected) in [
            (0, Eq, Int64(20), [true, false]),
            (0, Eq, Int64(50), [false, false]),
            (0, Gt, Int64(20), [false, true]),
            (0, Ge, Int64(20), [true, true]),
            (0, Lt, Int64(100), [true, false]),
            (0, Le, Int64(100), [true, true]),
            (0, Ne, Int64(20), [true, true]),
            // Values above the signed midpoint must compare as unsigned.
            (1, Gt, UInt32(1_000), [false, true]),
            (1, Lt, UInt32(1_000), [true, false]),
            (2, Gt, UInt64(1_000), [false, true]),
            (2, Eq, UInt64(u64::MAX), [false, true]),
            (3, Eq, Float64(0.0), [true, false]),
            (3, Gt, Float64(4.0), [false, true]),
            (4, Eq, Utf8("b".into()), [true, false]),
            (4, Gt, Utf8("z".into()), [false, true]),
            (4, Contains, Utf8("z".into()), [true, true]),
            // A target that does not match the stored type proves nothing.
            (0, Eq, Utf8("20".into()), [true, true]),
            (99, Eq, Int64(20), [true, true]),
        ] {
            assert_eq!(
                matches(&meta, col, op, target.clone()),
                expected,
                "col={col} op={op:?} target={target:?}"
            );
        }
    }

    #[test]
    fn missing_statistics_never_prune() {
        let meta = metadata(EnabledStatistics::None);
        assert_eq!(
            matches(&meta, 0, CompOp::Eq, PredTarget::Int64(50)),
            [true, true]
        );
    }
}

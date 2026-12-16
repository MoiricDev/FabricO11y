use arrow::datatypes::DataType;
use arrow::ipc::reader::StreamReader;
use fabric_arrow::{
    AGENTS_SCHEMA, FS_EVENTS_SCHEMA, LOGS_SCHEMA, METRICS_SCHEMA, TRACES_SCHEMA, UNITS_SCHEMA,
    encode_batches_to_ipc_stream, metrics_to_record_batch,
};
use fabric_core::MetricPoint;
use fabric_core::query_spec::{ColumnType, QueryDomain};
use std::io::Cursor;

fn expected_column_type(dt: &DataType) -> ColumnType {
    match dt {
        DataType::Utf8 => ColumnType::Utf8,
        DataType::Boolean => ColumnType::Boolean,
        DataType::Int64 => ColumnType::Int64,
        DataType::UInt32 => ColumnType::UInt32,
        DataType::UInt64 => ColumnType::UInt64,
        DataType::Float64 => ColumnType::Float64,
        other => panic!("unexpected Arrow DataType in FabricO11y schema: {other:?}"),
    }
}

#[test]
fn query_domain_pure_schema_matches_fabric_arrow_schemas_one_to_one() {
    let cases = [
        (QueryDomain::Metrics, METRICS_SCHEMA.as_ref()),
        (QueryDomain::Logs, LOGS_SCHEMA.as_ref()),
        (QueryDomain::Traces, TRACES_SCHEMA.as_ref()),
        (QueryDomain::Units, UNITS_SCHEMA.as_ref()),
        (QueryDomain::Fs, FS_EVENTS_SCHEMA.as_ref()),
        (QueryDomain::Agents, AGENTS_SCHEMA.as_ref()),
    ];
    for (domain, arrow_schema) in cases {
        let pure_fields = domain.fields();
        assert_eq!(
            pure_fields.len(),
            arrow_schema.fields().len(),
            "field count mismatch for {domain}"
        );
        for ((name, col_type), arrow_field) in pure_fields.iter().zip(arrow_schema.fields().iter())
        {
            assert_eq!(
                *name,
                arrow_field.name().as_str(),
                "column name mismatch for {domain}"
            );
            assert_eq!(
                *col_type,
                expected_column_type(arrow_field.data_type()),
                "column type mismatch for {domain}.{name}"
            );
            assert_eq!(domain.field_type(name), Some(*col_type));
        }
    }
}

#[test]
fn fabric_arrow_ipc_roundtrip_preserves_metric_batch_values() {
    let rows = vec![
        MetricPoint {
            timestamp_ms: 1_760_000_000_000,
            name: "foundry.achieved_tflops".into(),
            value: 312.5,
            host: "g15-01".into(),
            slice: "fabrico11y.slice".into(),
            unit: "tflops".into(),
            pid: Some(1337),
            labels_json: r#"{"correlation_id":"w11-arrow"}"#.into(),
        },
        MetricPoint {
            timestamp_ms: 1_760_000_001_000,
            name: "fleet.cu_burned".into(),
            value: 42.25,
            host: "g15-01".into(),
            slice: "fabrico11y.slice".into(),
            unit: "cu".into(),
            pid: None,
            labels_json: "{}".into(),
        },
    ];
    let batch = metrics_to_record_batch(&rows).expect("build metric batch");
    let ipc = encode_batches_to_ipc_stream(&METRICS_SCHEMA, &[batch]).expect("encode IPC");
    let mut reader = StreamReader::try_new(Cursor::new(ipc), None).expect("open IPC reader");
    let decoded = reader
        .next()
        .expect("at least one batch")
        .expect("valid decoded batch");
    assert_eq!(decoded.num_rows(), 2);
    assert_eq!(decoded.schema(), *METRICS_SCHEMA);
}

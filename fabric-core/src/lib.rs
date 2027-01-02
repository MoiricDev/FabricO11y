#![forbid(unsafe_code)]
//! Sans-I/O core domain models, path policy enforcement, statistical sketches,
//! Five Data Observability Pillar evaluators, and Signet receipt verification (Arrow-free).

pub mod ablation;
pub mod anomaly;
pub mod application_result {
    pub use fabric_evidence::application_result::*;
}
pub mod attribution;
pub mod calendar;
pub mod changepoint;
pub mod conventions;
pub mod edge_hud;
pub mod flight_deck;
pub mod observability;
pub mod evidence_manifest {
    pub use fabric_evidence::evidence_manifest::*;
}
pub mod worker_segment {
    pub use fabric_evidence::worker_segment::*;
}
pub mod facet;
pub mod fast_sketch;
pub mod fleet_engram;
pub mod guide;
pub mod inference_facets;
pub mod model;
pub mod moiric_ratchet;
pub mod paths;
pub mod query_spec;
pub mod retention;
pub mod ring;
pub mod scaling;
pub mod signet_receipt;
pub mod sketch;
pub mod terminal;

pub use ablation::{
    AblationError, AblationRecord, DEFAULT_ADDITIVE_BAND_BPS, InterferenceAnalysisOptions,
    InterferenceAnalysisRequest, InterferenceClass, InterferenceCoordinate, InterferenceMatrix,
    InterferenceMetric, MAX_ABLATION_BATCH_RECORDS, MAX_ABLATION_INPUT_BYTES,
    MAX_ABLATION_METRIC_MAGNITUDE, MAX_ABLATION_RUNG_ID, MAX_ADDITIVE_BAND_BPS, MAX_OVERLAP_BPS,
    MICRO_UNITS_SCALE, MetricInterference, MetricPolarity, NS_PER_TOK_RECIPROCAL_NUMERATOR,
    NormalizedAblationRecord, PairwiseInterferenceEntry, PostVonNeumannPattern,
    analyze_pairwise_interference, analyze_pairwise_interference_with_options,
    compute_delta_log_bps, decode_ablation_batch_json, decode_ablation_record_json,
    decode_and_analyze_interference_json, decode_and_analyze_interference_json_with_options,
    throughput_micro_to_ns_per_tok, validate_ablation_record,
};
pub use anomaly::{
    AnomalyScore, DriftContext, DriftReport, EwmaMadDetector, PillarFinding, PillarKind, Severity,
    evaluate_five_pillars,
};
pub use application_result::{
    ApplicationPayloadDigest, ApplicationResult, ApplicationResultError, ReportScope,
};
pub use attribution::{
    AttributionFinding, AttributionPair, StreamingBivariateAttribution, WelfordCovariance,
};
pub use calendar::{CivilDate, format_rfc3339_ns};
pub use changepoint::{NamedRegimeShift, PageHinkleyCusum, RegimeShiftFinding, ShiftDirection};
pub use evidence_manifest::{
    ArtifactContentDigest, ArtifactKind, ArtifactReference, AttemptManifest, AttemptManifestDigest,
    AttemptOverride, CanonicalRecordDigest, ClockProvenance, DigestAlgorithm, DigestClaim,
    DigestRepresentation, Disclosure, EffectiveInputs, ImmutableReference, MANIFEST_SCHEMA_VERSION,
    MAX_ATTEMPT_INPUT_OVERRIDES, MAX_ATTEMPT_OVERRIDES, MAX_MANIFEST_WIRE_BYTES, ManifestEnvelope,
    ManifestError, ObservationReference, OriginalArtifactDigest, PhysicalFileDigest,
    ProvenancedTime, RunManifest, RunManifestDigest,
};
pub use fast_sketch::FastDDSketch;
pub use fleet_engram::{
    EnergyMicroJoules, FLEET_CU_CEILING, FleetEngramAggregator, FleetEngramAlert,
    FleetEngramAlertKind, FleetEngramSample, FleetEngramSummary, MICROJOULES_PER_JOULE,
};
pub use inference_facets::{InferenceFacetProjector, InferenceRuntimeSample};
pub use model::{
    AgentSessionRecord, BlameEntry, BlameReport, BlameResource, CgroupSample, CliEnvelope,
    DoctorCheck, DoctorReport, FsChurnEntry, FsEventRecord, GpuDeviceStats, GraphEdgeRecord,
    HostSnapshot, HostWork, LogRecord, MemorySnapshot, MetricPoint, MountUsage, ProcessSample,
    PsiMetrics, PsiResource, SCHEMA_VERSION, SPINDLE_PROVENANCE_COLUMN, SelfHealthSummary,
    SliceSummary, SpindleProvenance, TraceSpanRecord, UnitRecord, ZramStats,
};
pub use moiric_ratchet::{
    EscalationParetoReport, EscalationPostureKind, EscalationPostureRank, EscalationPostureSample,
    MAX_ESCALATION_POSTURES, MAX_EVAL_NLL_REGRESSION_MICRO_NATS, MAX_MOIRIC_RATCHET_INPUT_BYTES,
    MAX_SSE_P95_OVER_P50_BPS, MAX_UI_FRAME_P99_US, MIN_SERVING_VRAM_FREE_MIB,
    MIN_SSE_P95_OVER_P50_BPS, MetricRatchetDelta, MetricRatchetTier, MoiricRatchetError,
    MoiricRatchetReport, MoiricRatchetRequest, RATCHET_DEADBAND_BPS, RatchetSnapshot,
    RatchetVerdict, decode_and_evaluate_moiric_ratchet_json, decode_moiric_ratchet_request_json,
    evaluate_moiric_ratchet,
};
pub use observability::{
    ALLOWED_TSDB_LABELS, Aggregation, AiAlertEvaluation, AiTrajectoryRow, AlertSeverity,
    CANONICAL_SIGNALS, CardinalityGuard, ChangeAnnotation, ChangeAnnotationBus, ChangeCategory,
    DashboardSpec, ExemplarRoute, FORBIDDEN_TSDB_ATTRIBUTES, FaultMatrixReport, FaultTestOutcome,
    HostGpuRow, LatencyHistogramQuantiles, MAX_ACTIVE_PROMPT_VERSIONS,
    MAX_OBSERVABILITY_INPUT_BYTES, MAX_PANEL_TITLE_LEN, MAX_TENANT_ID_CARDINALITY,
    MAX_TIER0_PANELS, MAX_TIME_REFRESH_S, MIN_TIME_REFRESH_S, ObservabilityError,
    ObservabilitySnapshot, PanelSpec, PanelTelemetry, Perspective, ReleaseDiffRecord, SERIES_GAP,
    SignalDescriptor, SignalKind, SnapshotSource, Tier, TraceSpanRow,
    WATCHDOG_HEARTBEAT_INTERVAL_S, WATCHDOG_PAGE_TIMEOUT_S, WatchdogEvaluator, WatchdogState,
    WatchdogStatus, canonical_tier0_dashboard, canonical_tier1_dashboards,
    decode_and_validate_dashboard_spec_json, demo_observability_snapshot, evaluate_ai_alerts,
    evaluate_slo_burn, lookup_signal, run_fault_injection_matrix, validate_dashboard_spec,
};
pub use paths::{
    DEFAULT_DATA_DIR, DEFAULT_TMP_DIR, PathPolicyError, StorageLayout, normalize_lexical_path,
    validate_non_tmp_path,
};
pub use query_spec::{
    ColumnType, QueryDomain, UnifiedQuerySpec, build_unified_sql, parse_duration_ms,
};
pub use ring::{
    DEFAULT_RING_BUDGET_BYTES, HotMetricRing, ROLLUP_BUCKET_MS, RingStats, align_rollup_bucket_ms,
    roundtrip_series_block,
};
pub use scaling::{
    AdvisorySeverity, CalculusConfig, CalculusEvent, CalculusTracker, HostEnvelope,
    ParquetCompressionProfile, ResourceBudget, RuntimeSample, ScalingAdvisory, ScalingIssue,
    ScalingMeasure, StorageTier, burn_rate_eta_secs, evaluate_snapshot, ratio_bps,
};
pub use signet_receipt::{
    COUNCIL_RECEIPT_MAGIC, MAX_RECEIPT_BYTES, SATURATION_RECEIPT_BYTES, SATURATION_RECEIPT_MAGIC,
    SignetReceiptError, SignetReceiptSummary, decode_signet_receipt,
};
pub use sketch::DDSketch;
pub use terminal::sanitize_terminal_text;
pub use worker_segment::{
    Admission as WorkerSegmentAdmission, Completeness as WorkerSegmentCompleteness,
    Error as WorkerSegmentError, Scope as WorkerSegmentScope, Verifier as WorkerSegmentVerifier,
};

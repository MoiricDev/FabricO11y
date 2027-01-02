#![forbid(unsafe_code)]
//! Pure Sans-I/O Layer-3 application facade for FabricO11y.
//!
//! `fabric-app` depends strictly on Layer-1 (`admission-kernel`, `fabric-core`)
//! and Layer-2 (`fabric-ports`). Zero concrete adapter dependencies and zero
//! ambient filesystem, socket, environment, or wall-clock I/O.

pub use admission_kernel::{Phase, Slot, reserve};
pub use fabric_core::facet::{FacetError, FacetSet};
pub use fabric_core::{
    ALLOWED_TSDB_LABELS, AblationError, AblationRecord, Aggregation, AiAlertEvaluation,
    AiTrajectoryRow, AlertSeverity, AttributionFinding, AttributionPair, CANONICAL_SIGNALS,
    CardinalityGuard, ChangeAnnotation, ChangeAnnotationBus, ChangeCategory, CivilDate, ColumnType,
    DEFAULT_ADDITIVE_BAND_BPS, DashboardSpec, EnergyMicroJoules, EscalationParetoReport,
    EscalationPostureKind, EscalationPostureRank, EscalationPostureSample, ExemplarRoute,
    FORBIDDEN_TSDB_ATTRIBUTES, FastDDSketch, FaultMatrixReport, FaultTestOutcome,
    FleetEngramAggregator, FleetEngramSample, FleetEngramSummary, HostGpuRow,
    InferenceFacetProjector, InferenceRuntimeSample, InterferenceAnalysisOptions,
    InterferenceAnalysisRequest, InterferenceClass, InterferenceCoordinate, InterferenceMatrix,
    InterferenceMetric, LatencyHistogramQuantiles, MAX_ABLATION_BATCH_RECORDS,
    MAX_ABLATION_INPUT_BYTES, MAX_ABLATION_METRIC_MAGNITUDE, MAX_ABLATION_RUNG_ID,
    MAX_ACTIVE_PROMPT_VERSIONS, MAX_ADDITIVE_BAND_BPS, MAX_ESCALATION_POSTURES,
    MAX_EVAL_NLL_REGRESSION_MICRO_NATS, MAX_MOIRIC_RATCHET_INPUT_BYTES,
    MAX_OBSERVABILITY_INPUT_BYTES, MAX_OVERLAP_BPS, MAX_PANEL_TITLE_LEN, MAX_SSE_P95_OVER_P50_BPS,
    MAX_TENANT_ID_CARDINALITY, MAX_TIER0_PANELS, MAX_TIME_REFRESH_S, MAX_UI_FRAME_P99_US,
    MICRO_UNITS_SCALE, MIN_SERVING_VRAM_FREE_MIB, MIN_SSE_P95_OVER_P50_BPS, MIN_TIME_REFRESH_S,
    MetricInterference, MetricPolarity, MetricRatchetDelta, MetricRatchetTier, MoiricRatchetError,
    MoiricRatchetReport, MoiricRatchetRequest, NS_PER_TOK_RECIPROCAL_NUMERATOR,
    NormalizedAblationRecord, ObservabilityError, ObservabilitySnapshot, PageHinkleyCusum,
    PairwiseInterferenceEntry, PanelSpec, PanelTelemetry, Perspective, PostVonNeumannPattern,
    QueryDomain, RATCHET_DEADBAND_BPS, RatchetSnapshot, RatchetVerdict, RegimeShiftFinding,
    ReleaseDiffRecord, SignalDescriptor, SignalKind, SignetReceiptError, SignetReceiptSummary,
    StorageLayout, StreamingBivariateAttribution, Tier, TraceSpanRow, UnifiedQuerySpec,
    WATCHDOG_HEARTBEAT_INTERVAL_S, WATCHDOG_PAGE_TIMEOUT_S, WatchdogEvaluator, WatchdogState,
    WatchdogStatus, analyze_pairwise_interference, analyze_pairwise_interference_with_options,
    build_unified_sql, canonical_tier0_dashboard, canonical_tier1_dashboards,
    compute_delta_log_bps, conventions, decode_ablation_batch_json, decode_ablation_record_json,
    decode_and_analyze_interference_json, decode_and_analyze_interference_json_with_options,
    decode_and_evaluate_moiric_ratchet_json, decode_and_validate_dashboard_spec_json,
    decode_moiric_ratchet_request_json, decode_signet_receipt, demo_observability_snapshot,
    evaluate_ai_alerts, evaluate_moiric_ratchet, evaluate_slo_burn, format_rfc3339_ns,
    lookup_signal, run_fault_injection_matrix, throughput_micro_to_ns_per_tok,
    validate_ablation_record, validate_dashboard_spec,
};
pub use fabric_ports::{
    ColumnarQueryRequest, ColumnarQuerySummary, DriftEvaluationOutcome, DriftEvaluationPort,
    DriftEvaluationRequest, FleetTelemetryPage, FleetTelemetryPort, FleetTelemetryQuery,
    InferenceFacetProjectionPort, InferenceTurnReading, IngestedReceiptRecord, LineageQueryRequest,
    LineageQuerySummary, PortError, ReceiptIngestAck, ReceiptIngestPort, ReceiptKind,
    TelemetryMetricSample, TelemetryQueryPort,
};

use std::path::Path;

/// Machine-readable descriptor matching one active entry in `docs/architecture/capabilities.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityDescriptor {
    pub id: &'static str,
    pub owner: &'static str,
    pub layer: &'static str,
    pub status: &'static str,
    pub api_surface: &'static str,
    pub cli_command: &'static str,
    pub input_formats: &'static [&'static str],
    pub output_formats: &'static [&'static str],
    pub complexity: &'static str,
}

/// Exhaustive catalog of every active FabricO11y capability (1:1 with `capabilities.toml`).
pub const CAPABILITY_CATALOG: &[CapabilityDescriptor] = &[
    CapabilityDescriptor {
        id: "admission-kernel",
        owner: "admission-kernel::Slot",
        layer: "kernel",
        status: "active",
        api_surface: "fabric_app::FabricApp::reserve_admission_slot",
        cli_command: "fabric doctor",
        input_formats: &["args"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(1) time, O(1) space",
    },
    CapabilityDescriptor {
        id: "sans-io-calendar",
        owner: "fabric-core::calendar::CivilDate",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::format_rfc3339_ns",
        cli_command: "fabric snapshot",
        input_formats: &["args"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(1) time, O(1) space",
    },
    CapabilityDescriptor {
        id: "fast-ddsketch",
        owner: "fabric-core::fast_sketch::FastDDSketch",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::summarize_quantiles",
        cli_command: "fabric query",
        input_formats: &["args", "parquet"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(n) insert sweep, O(1) per sample, 0 B heap",
    },
    CapabilityDescriptor {
        id: "changepoint-cusum",
        owner: "fabric-core::changepoint::PageHinkleyCusum",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::detect_regime_shifts",
        cli_command: "fabric drift",
        input_formats: &["args", "parquet"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(n) time, <= 64 B inline state",
    },
    CapabilityDescriptor {
        id: "bivariate-attribution",
        owner: "fabric-core::attribution::StreamingBivariateAttribution",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::attribute_bivariate",
        cli_command: "fabric drift --sovereign",
        input_formats: &["args", "parquet"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(n) time, O(1) inline space",
    },
    CapabilityDescriptor {
        id: "path-policy",
        owner: "fabric-core::paths::StorageLayout",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::validate_storage_path",
        cli_command: "fabric doctor",
        input_formats: &["args", "path"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(p) time and space in path components",
    },
    CapabilityDescriptor {
        id: "telemetry-conventions",
        owner: "fabric-core::conventions::NUMERIC",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::telemetry_conventions",
        cli_command: "fabric query",
        input_formats: &["args"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(1) time, O(1) space",
    },
    CapabilityDescriptor {
        id: "fleet-engram-telemetry",
        owner: "fabric-core::fleet_engram::FleetEngramAggregator",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::aggregate_fleet_engram",
        cli_command: "fabric drift --sovereign",
        input_formats: &["json", "parquet"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(n) time, O(1) auxiliary space",
    },
    CapabilityDescriptor {
        id: "signet-receipt-ingest",
        owner: "fabric-core::signet_receipt::decode_signet_receipt",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::ingest_signet_receipt",
        cli_command: "fabric ingest-receipt",
        input_formats: &["sgntsat", "sgntcoun", "json"],
        output_formats: &["json", "ndjson", "text"],
        complexity: "O(n) time and space in receipt bytes (<= 1 MiB)",
    },
    CapabilityDescriptor {
        id: "sovereign-causal-lineage",
        owner: "fabric-graph::sovereign_lineage::build_sovereign_lineage",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::query_lineage",
        cli_command: "fabric lineage",
        input_formats: &["args", "parquet"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(E log V) time, O(V + E) space",
    },
    CapabilityDescriptor {
        id: "arrow-ipc-schemas",
        owner: "fabric-arrow::METRICS_SCHEMA",
        layer: "adapter",
        status: "active",
        api_surface: "fabric_arrow::encode_batches_to_ipc_stream",
        cli_command: "fabric snapshot --arrow",
        input_formats: &["args"],
        output_formats: &["arrow"],
        complexity: "O(R * C) time and space in rows and columns",
    },
    CapabilityDescriptor {
        id: "columnar-query-engine",
        owner: "fabric-query::columnar::ColumnarExecutor",
        layer: "adapter",
        status: "active",
        api_surface: "fabric_app::FabricApp::compile_unified_query",
        cli_command: "fabric query",
        input_formats: &["args", "parquet"],
        output_formats: &["json", "arrow", "table"],
        complexity: "O(R) streaming evaluation over pinned row groups",
    },
    CapabilityDescriptor {
        id: "ablation-interference-analyzer",
        owner: "fabric-core::ablation::analyze_pairwise_interference",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::analyze_interference",
        cli_command: "fabric analyze-interference / fabric ingest-ablation",
        input_formats: &["json"],
        output_formats: &["json", "ndjson", "text"],
        complexity: "O(R log R + P * M) time, O(R + P * M) space",
    },
    CapabilityDescriptor {
        id: "unified-observability-tui",
        owner: "fabric-core::observability::validate_dashboard_spec",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::validate_dashboard_spec",
        cli_command: "fabric tui",
        input_formats: &["json"],
        output_formats: &["ansi", "json", "png"],
        complexity: "O(N + P) time and space in input bytes (<= 4 MiB) and panels (<= 15)",
    },
    CapabilityDescriptor {
        id: "moiric-ratchet-and-ui-projector",
        owner: "fabric-core::moiric_ratchet::evaluate_moiric_ratchet",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::evaluate_moiric_ratchet",
        cli_command: "fabric evaluate-ratchet",
        input_formats: &["json"],
        output_formats: &["json", "ndjson", "text"],
        complexity: "O(N + P^2) time and O(N + P) space in input bytes (<= 16 MiB) and postures",
    },
    CapabilityDescriptor {
        id: "inference-facet-projector",
        owner: "fabric-core::inference_facets::InferenceFacetProjector",
        layer: "core",
        status: "active",
        api_surface: "fabric_app::FabricApp::project_inference_facets",
        cli_command: "fabric facets project-turn",
        input_formats: &["json"],
        output_formats: &["json"],
        complexity: "O(1) stateless project_snapshot; O(log M) stateful project_sample (M <= 16 models)",
    },
];

/// Approximate quantile summary computed with zero-allocation [`FastDDSketch`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuantileSummary {
    pub count: u64,
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
}

/// Pure Layer-3 Sans-I/O application facade for FabricO11y.
pub struct FabricApp;

impl FabricApp {
    /// Returns the complete active capability catalog (`O(1)` time, `O(1)` space).
    #[must_use]
    pub const fn capabilities() -> &'static [CapabilityDescriptor] {
        CAPABILITY_CATALOG
    }

    /// Exercises verified [`admission_kernel::Slot`] reservation and publication (`O(1)` time/space).
    pub fn reserve_admission_slot(
        slot_id: u16,
        capacity: usize,
        payload_bytes: usize,
    ) -> Result<usize, PortError> {
        reserve(capacity, 0, payload_bytes).ok_or(PortError::CapacityExceeded)?;
        let mut slot = Slot::new(usize::from(slot_id), capacity);
        if !slot.reserve() || !slot.publish(payload_bytes) {
            return Err(PortError::CapacityExceeded);
        }
        let leased = slot.lease().ok_or(PortError::CapacityExceeded)?;
        let _ = slot.release();
        Ok(leased)
    }

    /// Formats a UTC Unix nanosecond timestamp as RFC 3339 without clock/chrono I/O (`O(1)`).
    #[must_use]
    pub fn format_rfc3339_ns(timestamp_ns: i64) -> String {
        format_rfc3339_ns(timestamp_ns).unwrap_or_default()
    }

    /// Computes approximate `p50`/`p95`/`p99` quantiles via inline [`FastDDSketch<512>`] (`O(n)` time, `O(1)` space).
    #[must_use]
    pub fn summarize_quantiles(samples: &[f64]) -> QuantileSummary {
        let mut sketch = FastDDSketch::<512>::default();
        for &v in samples {
            sketch.insert(v);
        }
        QuantileSummary {
            count: sketch.count(),
            p50: sketch.quantile(0.50),
            p95: sketch.quantile(0.95),
            p99: sketch.quantile(0.99),
        }
    }

    /// Runs sequential Page-Hinkley/CUSUM regime-shift detection over `values` (`O(n)` time, `O(S)` output).
    #[must_use]
    pub fn detect_regime_shifts(
        values: &[f64],
        delta: f64,
        threshold: f64,
        warmup_samples: u32,
    ) -> Vec<RegimeShiftFinding> {
        let mut detector = PageHinkleyCusum::new(delta, threshold, warmup_samples);
        let mut findings = Vec::new();
        for &v in values {
            if let Some(finding) = detector.observe(v) {
                findings.push(finding);
            }
        }
        findings
    }

    /// Computes Pébay online bivariate correlation/OLS attribution for a canonical pair (`O(n)` time, `O(1)` space).
    #[must_use]
    pub fn attribute_bivariate(
        pair: AttributionPair,
        samples: &[(f64, f64)],
    ) -> AttributionFinding {
        let mut tracker = StreamingBivariateAttribution::new();
        for &(x, y) in samples {
            tracker.observe(pair, x, y);
        }
        tracker.summary(pair)
    }

    /// Validates a non-tmpfs storage directory lexically and builds [`StorageLayout`] (`O(p)` time/space).
    pub fn validate_storage_path(path: &str) -> Result<StorageLayout, PortError> {
        StorageLayout::new(Path::new(path)).map_err(|e| PortError::InvalidInput(e.to_string()))
    }

    /// Returns the canonical numeric sovereign telemetry attribute names (`O(1)`).
    #[must_use]
    pub const fn telemetry_conventions() -> &'static [&'static str] {
        conventions::NUMERIC
    }

    /// Aggregates multi-slot Colab fleet saturation, Engram overlap, and energy telemetry (`O(n)` time, `O(1)` space).
    #[must_use]
    pub fn aggregate_fleet_engram(
        samples: &[FleetEngramSample],
        cu_ceiling: f64,
    ) -> FleetEngramSummary {
        let mut agg = FleetEngramAggregator::with_cu_ceiling(cu_ceiling);
        for sample in samples {
            agg.observe(sample);
        }
        agg.finish()
    }

    /// Decodes and verifies a Signet `SGNTSAT\0`, `SGNTCOUN`, or JSON receipt and optionally persists it through [`ReceiptIngestPort`].
    ///
    /// Complexity: `O(N)` time and space in `raw.len()`.
    pub fn ingest_signet_receipt(
        raw: &[u8],
        sink: Option<&mut dyn ReceiptIngestPort>,
    ) -> Result<(SignetReceiptSummary, Option<ReceiptIngestAck>), PortError> {
        let summary =
            decode_signet_receipt(raw).map_err(|e| PortError::VerificationFailed(e.to_string()))?;
        let ack = match sink {
            Some(port) => {
                let kind = if summary.kind == "teacher_council" {
                    ReceiptKind::TeacherCouncil
                } else {
                    ReceiptKind::FoundrySaturation
                };
                let record = IngestedReceiptRecord {
                    kind,
                    version: summary.version,
                    receipt_sha256: summary.receipt_sha256_bytes().unwrap_or([0u8; 32]),
                    artifact_sha256: summary.artifact_sha256_bytes().unwrap_or([0u8; 32]),
                    verdict: summary.verdict.clone(),
                    healthy: summary.healthy,
                    timestamp_ns: summary.timestamp_ns,
                    achieved_tflops: summary.achieved_tflops,
                    hbm_bw_gbps: summary.hbm_bw_gbps,
                    active_vram_bytes: summary.active_vram_bytes,
                    energy_microjoules: summary.energy_microjoules,
                    tokens_processed: summary.tokens_processed,
                    vote_count: summary.vote_count,
                };
                Some(port.record_receipt(&record)?)
            }
            None => None,
        };
        Ok((summary, ack))
    }

    /// Compiles a schema-validated SQL query for a [`UnifiedQuerySpec`] (`O(W + G + A)` time/space).
    pub fn compile_unified_query(
        spec: &UnifiedQuerySpec,
        default_order: Option<&str>,
    ) -> Result<String, PortError> {
        build_unified_sql(spec, default_order).map_err(PortError::InvalidInput)
    }

    /// Fetches a bounded page of fleet telemetry through [`FleetTelemetryPort`] (`O(1)` port dispatch).
    pub fn fetch_fleet_telemetry(
        port: &dyn FleetTelemetryPort,
        query: &FleetTelemetryQuery,
    ) -> Result<FleetTelemetryPage, PortError> {
        port.fetch_telemetry(query)
    }

    /// Evaluates anomaly and drift signals through [`DriftEvaluationPort`] (`O(1)` port dispatch).
    pub fn evaluate_drift(
        port: &dyn DriftEvaluationPort,
        request: &DriftEvaluationRequest,
    ) -> Result<DriftEvaluationOutcome, PortError> {
        port.evaluate_drift(request)
    }

    /// Dispatches a causal lineage query through [`TelemetryQueryPort`] (`O(1)` port dispatch).
    pub fn query_lineage(
        port: &dyn TelemetryQueryPort,
        request: &LineageQueryRequest,
    ) -> Result<LineageQuerySummary, PortError> {
        port.query_lineage(request)
    }

    /// Validates a [`UnifiedQuerySpec`] and dispatches execution through [`TelemetryQueryPort`].
    pub fn execute_columnar_query(
        port: &dyn TelemetryQueryPort,
        spec: &UnifiedQuerySpec,
    ) -> Result<ColumnarQuerySummary, PortError> {
        let _ = Self::compile_unified_query(spec, None)?;
        port.execute_columnar_query(&ColumnarQueryRequest {
            domain: spec.domain.to_string(),
            since_ms: spec.since_ms,
            where_clauses: spec.where_clauses.clone(),
            limit: spec.limit,
        })
    }

    /// Validates and normalizes one structured 4-rung ablation record (`O(K log K)` time, `O(K)` space).
    pub fn ingest_ablation(
        record: &AblationRecord,
    ) -> Result<NormalizedAblationRecord, AblationError> {
        validate_ablation_record(record)
    }

    /// Strictly decodes and normalizes a single JSON ablation record or bounded JSON array (`O(N)` time/space).
    pub fn ingest_ablation_json(
        raw: &[u8],
    ) -> Result<Vec<NormalizedAblationRecord>, AblationError> {
        decode_ablation_batch_json(raw)
    }

    /// Computes the deterministic pairwise constructive/destructive hardware interference matrix
    /// (`Delta_AB = M_AB - M_A - M_B + M_0`) in checked integer micro-units / basis points
    /// (`O(R log R + P * M)` time, `O(R + P * M)` space).
    pub fn analyze_interference(
        records: &[AblationRecord],
        additive_band_bps: u32,
    ) -> Result<InterferenceMatrix, AblationError> {
        analyze_pairwise_interference(records, additive_band_bps)
    }

    /// Computes the deterministic pairwise constructive/destructive hardware interference matrix
    /// under explicit [`InterferenceAnalysisOptions`] (default: `AdditiveEffectiveNsPerTok`,
    /// `DEFAULT_ADDITIVE_BAND_BPS = 50`, zero-float `delta_log_bps`, optional live dual-rail
    /// NVML + RAPL power verification; `O(R log R + P * M)` time/space).
    pub fn analyze_interference_with_options(
        records: &[AblationRecord],
        options: InterferenceAnalysisOptions,
    ) -> Result<InterferenceMatrix, AblationError> {
        analyze_pairwise_interference_with_options(records, options)
    }

    /// Strictly decodes a JSON ablation batch or request object and computes the pairwise
    /// hardware interference matrix (`O(N + R log R + P * M)` time/space).
    pub fn analyze_interference_json(
        raw: &[u8],
        additive_band_bps_override: Option<u32>,
    ) -> Result<InterferenceMatrix, AblationError> {
        decode_and_analyze_interference_json(raw, additive_band_bps_override)
    }

    /// Strictly decodes a JSON ablation batch or request object and computes the pairwise
    /// hardware interference matrix with explicit coordinate, deadband, and live-joules
    /// verification overrides (`O(N + R log R + P * M)` time/space).
    pub fn analyze_interference_json_with_options(
        raw: &[u8],
        coordinate_override: Option<InterferenceCoordinate>,
        additive_band_bps_override: Option<u32>,
        require_live_joules_override: bool,
    ) -> Result<InterferenceMatrix, AblationError> {
        decode_and_analyze_interference_json_with_options(
            raw,
            coordinate_override,
            additive_band_bps_override,
            require_live_joules_override,
        )
    }

    /// Validates a Dashboard-as-Code specification against Invariants 1–4 (`O(P)` time, `O(1)` space).
    pub fn validate_dashboard_spec(spec: &DashboardSpec) -> Result<(), ObservabilityError> {
        validate_dashboard_spec(spec)
    }

    /// Strictly decodes and validates a Dashboard-as-Code JSON payload (`O(N)` time/space).
    pub fn validate_dashboard_spec_json(raw: &[u8]) -> Result<DashboardSpec, ObservabilityError> {
        decode_and_validate_dashboard_spec_json(raw)
    }

    /// Evaluates multi-window SLO error-budget burn (`1h > 14.4 && 5m > 14.4` Page; `24h > 3.0 && 2h > 3.0` Ticket).
    #[must_use]
    pub const fn evaluate_slo_burn(
        burn_1h_milli: u64,
        burn_5m_milli: u64,
        burn_24h_milli: u64,
        burn_2h_milli: u64,
    ) -> AlertSeverity {
        evaluate_slo_burn(burn_1h_milli, burn_5m_milli, burn_24h_milli, burn_2h_milli)
    }

    /// Evaluates fast AI proxies (`5m–15m` Page) vs. async semantic evals (`1h–6h` Ticket).
    #[must_use]
    pub const fn evaluate_ai_alerts(
        fast_proxy_window_s: u32,
        fast_proxy_error_bps: u32,
        fast_proxy_latency_ratio_bps: u32,
        async_eval_window_s: u32,
        async_eval_drift_bps: u32,
    ) -> AiAlertEvaluation {
        evaluate_ai_alerts(
            fast_proxy_window_s,
            fast_proxy_error_bps,
            fast_proxy_latency_ratio_bps,
            async_eval_window_s,
            async_eval_drift_bps,
        )
    }

    /// Evaluates out-of-band watchdog liveness (`60s` heartbeat / `180s` out-of-band page).
    #[must_use]
    pub fn evaluate_watchdog_liveness(
        last_heartbeat_s: Option<i64>,
        now_s: i64,
        ingest_drop_bps: u32,
    ) -> WatchdogStatus {
        WatchdogEvaluator::evaluate(last_heartbeat_s, now_s, ingest_drop_bps)
    }

    /// Evaluates candidate vs. incumbent promotion under the two-tier `50 bps` additive deadband
    /// and ranks empirical `MoE E_ext` escalation postures by Pareto dominance (`O(P^2)` time, `O(P)` space).
    pub fn evaluate_moiric_ratchet(
        req: &MoiricRatchetRequest,
    ) -> Result<MoiricRatchetReport, MoiricRatchetError> {
        evaluate_moiric_ratchet(req)
    }

    /// Strictly decodes lossless JSON (`<= 16 MiB`) and evaluates the Moiric promotion ratchet
    /// and escalation posture Pareto frontier (`O(N + P^2)` time, `O(N + P)` space).
    pub fn evaluate_moiric_ratchet_json(
        raw: &[u8],
    ) -> Result<MoiricRatchetReport, MoiricRatchetError> {
        decode_and_evaluate_moiric_ratchet_json(raw)
    }

    /// Projects one turn-level inference sample into a validated `fabric.facets.v1` snapshot.
    pub fn project_inference_facets(
        sample: &InferenceRuntimeSample,
    ) -> Result<fabric_core::facet::FacetSet, fabric_core::facet::FacetError> {
        InferenceFacetProjector::project_snapshot(sample)
    }
}

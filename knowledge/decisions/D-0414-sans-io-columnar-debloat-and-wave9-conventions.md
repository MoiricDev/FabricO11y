# D-0414 · Sans-I/O Columnar Query Engine, DataFusion/Chrono Retirement, and Wave 9 Silicon Health Conventions

## Context

`fabric-query` previously pulled `datafusion = "=55.0.0"` (`~220+` transitive crates, `+119 MiB` release binary bloat) and `tokio`, while `fabric-core`, `fabric-store`, `fabric-collect`, `fabric-query`, and `fabric-cli` depended on `chrono` solely for UTC `YYYY-MM-DD` partition dates and millisecond timestamps. Meanwhile, every `Projection` operation (`capabilities`, `list_runs`, `run_summary`, `tool_summary`, `service_summary`, `activity`, `evidence`) and every `UnifiedQuerySpec` domain query (`metrics`, `logs`, `traces`, `units`, `fs`, `agents`) is structurally typed and bounded, and `fabric-query/src/unified.rs` already owned all Parquet footer, Thrift, Arrow IPC, dictionary, TOCTOU, and `GreedyMemoryPool` guards over `PinnedParquetExec`.

At the same time, Wave 9 introduces phase-aware silicon governance, energy-per-warrant telemetry, disaggregated MoE mesh TOPLOC verification, and software-defined ECC hardware fault quarantine across the five-repository stack.

## Decision

1. **Retire `datafusion = "=55.0.0"` and `tokio` from `fabric-query`:**
   - Replace DataFusion's `memory_pool` with a zero-dependency lock-free `GreedyMemoryPool`, `MemoryConsumer`, and RAII `MemoryReservation` (`fabric-query/src/memory_pool.rs`).
   - Replace DataFusion's SQL planner and `SessionContext` with a typed Sans-I/O columnar plan compiler (`fabric-query/src/columnar_plan.rs`) and streaming executor (`fabric-query/src/columnar.rs`) implementing projection pushdown, exact typed predicates (`Int64`, `UInt32`, `UInt64`, `Float64`, `Boolean`, `Utf8`), `fabric_attr_str`/`fabric_attr_num` + `correlation_id` coalesce evaluation, `O(R log L)` bounded top-K raw scans, `O(R + G log G)` pool-bounded hash group-by, and hybrid exact/`FastDDSketch<512>` continuous quantiles (preserving IEEE `[-1e284, 1e284]` Float64 poisoning to Arrow NULL).
   - Replace `Projection::execute` (`fabric-query/src/lib.rs`) with sequential one-file-at-a-time `ParquetRecordBatchReaderBuilder` scans preserving exact `u128` duration sums, `<= 256` distinct gap coverage, deterministic keyset cursors, cooperative cancellation/deadlines, and `< 48` peak open FDs across 1,024 segments under `RLIMIT_NOFILE = 64`.
   - Back `PinnedParquetExec` with `std::thread::spawn` and bounded `std::sync::mpsc::sync_channel(2)`, preserving all Parquet/Thrift/IPC/OOM/TOCTOU security invariants with zero `tokio` dependency in `fabric-query`.
2. **Retire `chrono` across `fabric-core`, `fabric-store`, `fabric-collect`, `fabric-query`, and `fabric-cli`:**
   - Implement a `#![no_std]`-compatible proleptic Gregorian `CivilDate` calendar (`fabric-core/src/calendar.rs`) using Howard Hinnant's `O(1)` integer `days_from_civil`/`civil_from_days` algorithms, strict `YYYY-MM-DD` parsing/formatting, and RFC 3339 nanosecond formatting.
   - Route CLI/storage/collector wall-clock reads through `std::time::SystemTime::UNIX_EPOCH` (`fabric_store::now_unix_ms`, `fabric_store::today_utc`), and run `fabric` CLI subcommands synchronously (instantiating a `tokio` runtime only for resident `fabric daemon` and `production-ready` probes).
3. **Add Wave 9 Silicon, Energy, Mesh, and Hardware Health Conventions (`fabric-core/src/conventions.rs`) and Surface in `fabric doctor` / `fabric drift --sovereign`:**
   - Standardize 15 keys: `silicon.phase`, `energy.joules_per_token`, `energy.joules_per_warrant`, `acumen.l2_persist_bytes`, `acumen.elastic_t0_fastpath_ratio_ppm`, `acumen.spec_accept_len`, `acumen.quest_kv_ratio_ppm`, `mesh.rtt_us`, `mesh.toploc_verdict`, `mesh.fallback_t2_count`, `hardware.component`, `hardware.symptom`, `hardware.smid_or_core`, `hardware.accommodation`, and `hardware.quarantined_pages`.
   - Ingest all 15 attributes into `NomosStage` / `AcumenStage` (`fabric-graph`), compute `SiliconHealthSummary` and energy/mesh regime shifts in `fabric-query::sovereign`, emit `Severity::Warn`/`Severity::Critical` findings in `fabric drift --sovereign`, and append a non-mutating `silicon_hardware_health` `DoctorCheck` in `fabric doctor`.

## Alternatives Considered

- **Retaining DataFusion behind an optional Cargo feature:** Rejected because every supported `Projection` and `UnifiedQuerySpec` query is fixed-grammar and structurally typed; keeping DataFusion in the workspace lockfile preserves unnecessary compile and audit surface.
- **Using an external date/time crate (`time` or `jiff`) instead of `CivilDate`:** Rejected because the workspace only needs UTC proleptic Gregorian calendar arithmetic (`O(1)`, ~160 LOC, zero dependencies, `#![no_std]`-ready).

## Consequences

- `fabric` stripped release binary shrinks from `~123 MiB` to `< 12 MiB` with `0` `datafusion` and `0` `chrono` dependencies in `fabric-cli` and `0` `tokio` in `fabric-query`.
- `verification/architecture.toml`, `docs/architecture.md`, `docs/dependency-review.md`, and `Cargo.lock` reflect the pruned dependency graph.
- Revisit only if future requirements introduce general-purpose ad-hoc SQL joins across arbitrary external schemas.

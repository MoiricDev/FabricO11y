# D-0413 · Sovereign Epistemic Observability, Zero-Alloc Sketches, and Causal Lineage

## Context

The sovereign five-repository stack (`Nomos`, `Acumen`, `Imprint`, `HexCore`, and `FabricO11y`) requires bounded, deterministic observability over host slice health, tiered MoE memory residency (`T0`, `T1`, and `T2`), sleep-LoRA consolidation canaries, and epistemic turn and warrant outcomes without relaxing FabricO11y invariants:

- Zero `/tmp` or `/dev/shm` usage anywhere.
- Zero UI scope (`--json`, `--arrow`, and `--table` CLI outputs only).
- Strictly Sans-I/O `fabric-core` and `fabric-graph` crates (zero filesystem, socket, environment, or async calls).
- Zero new Cargo dependencies (`Cargo.lock` and `verification/architecture.toml` invariant).

## Decision

1. **Zero-Allocation `FastDDSketch<512>` (`fabric-core/src/fast_sketch.rs`):**
   Replace dynamic `BTreeMap` allocation churn on hot telemetry ingest with a fixed inline circular array `[u64; N]` (`N = 512`) providing `O(1)` worst-case `insert(v)` with `0 B` heap allocation and symmetric boundary collapse, `O(N)` `merge`, and `O(N)` `quantile(q)` while preserving `DDSketch` compatibility.
2. **Cache-Line `PageHinkleyCusum` (`fabric-core/src/changepoint.rs`):**
   Add a two-sided sequential Page-Hinkley/CUSUM detector (`size_of::<PageHinkleyCusum>() <= 64` bytes, `O(1)` time, `0 B` heap) catching sustained step shifts (`accelerator.clock_mhz` P-state drops, `acumen.t2_hits` bursts, `imprint.delta_nll_ub_unats` drift, `acumen.top32_entropy_unats` runaway) that `EwmaMadDetector` misses as its EWMA adapts.
3. **Online Pébay `StreamingBivariateAttribution` (`fabric-core/src/attribution.rs`):**
   Add `WelfordCovariance` and `StreamingBivariateAttribution` (`O(1)` time and space per pair, inline `[WelfordCovariance; 4]`) outputting Pearson `r`, OLS slope `beta`, and `r^2` across `(step_latency_ms, psi_mem_some)`, `(step_latency_ms, acumen.t2_hits)`, `(step_latency_ms, accel.clock_mhz)`, and `(turn_tokens, acumen.vsa_cycle_q16)`. Wire `FastDDSketch`, `PageHinkleyCusum`, and `StreamingBivariateAttribution` cleanly into `DriftContext`, `DriftReport`, and `evaluate_five_pillars`.
4. **Sovereign Attribute Constants, UDFs, and Sans-I/O Causal Lineage (`fabric-core/src/conventions.rs`, `fabric-query/src/unified.rs`, `fabric-graph/src/sovereign_lineage.rs`, `fabric-query/src/sovereign.rs`, `fabric-cli/src/sovereign.rs`):**
   Define sovereign attribute constants in `fabric-core/src/conventions.rs` (`accelerator.clock_mhz`, `acumen.{t0_hits,t1_hits,t2_hits,top32_entropy_unats,router_dispersion_ppm,vsa_cycle_q16,lora_sha256,d8_hash}`, `hexcore.{warrant_status,voc_action}`, and `imprint.{delta_nll_ub_unats,canary_verdict}`), register `fabric_attr_str` and `fabric_attr_num` DataFusion scalar UDFs in `fabric-query`, join `Nomos -> Acumen -> Imprint -> HexCore` stages deterministically in `O(E log V)` time (`BTreeMap` keyed by `correlation_id`), and expose `fabric query sovereign`, `--sovereign-lineage`, and `fabric drift --sovereign` (`--json` and `--table`).

## Alternatives Considered

- **Dynamic `BTreeMap` or external quantile and statistics crates:** Rejected because dynamic tree nodes churn the heap on hot ingest and external crates mutate `Cargo.lock` and `verification/architecture.toml`.
- **Adding `fabric-graph` as a dependency of `fabric-core` for `DriftReport`:** Rejected to keep the crate DAG acyclic (`fabric-graph -> fabric-core`); `fabric-cli` composes `SovereignDriftPayload` at the CLI boundary.

## Consequences

- `Cargo.lock`, `verification/architecture.toml`, `registry/`, and `fabric/` remain byte-for-byte unchanged (`0` new dependencies).
- Room 1 counting-allocator tests prove `0` heap allocations for `FastDDSketch::<512>::{insert,merge,quantile}`, compile-time assertions enforce `size_of::<PageHinkleyCusum>() <= 64`, and static source tests guard Sans-I/O boundaries.
- Revisit if future high-cardinality fleet workloads require streaming approximate distinct counters or promoted Parquet columns for `acumen.*` or `hexcore.*` attributes.

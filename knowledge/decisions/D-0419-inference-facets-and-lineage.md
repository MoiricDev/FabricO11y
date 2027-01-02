# D-0419 · Inference Conventions, `fabric.facets.v1` Projector, and Enriched `HexCoreStage` Lineage

## Context

`HexCore` runs autonomous inference turns across local sovereign endpoints (`Acumen`), remote serverless endpoints (`Fireworks`), and hybrid split-pool egress. Previously, `fabric-core::conventions` lacked standardized `inference.*` keys for provider, model, service tier, cache hit ratio, TTFT, capacity retries, and embedding dimensions, `HexCoreStage` dropped those fields during `O(E log V)` sovereign causal lineage joins, and runtimes had to hand-craft `fabric.facets.v1` JSON snapshots instead of sharing a deterministic Sans-I/O projector.

## Decision

1. Add canonical `inference.{provider,model,service_tier,stop_reason}` string conventions, `hexcore.fast_path_within_budget`, and numeric keys (`inference.{cache_hit_bps,reasoning_share_bps,ttft_ms,stream_ms,capacity_retries,embedding_dims}`, `tokens.{billed_input,cached_read,billed_output,reasoning}`, `hexcore.total_overhead_us`) to `fabric-core::conventions` so columnar queries and drift detectors can filter and attribute inference turns without migrations.
2. Add pure Sans-I/O `fabric-core::inference_facets::InferenceFacetProjector` emitting validated `fabric.facets.v1` `FacetEvent::Snapshot` on first sight, after `SILENT_AFTER_MS` (`15_000 ms`), or on state/note transitions (`Warn` on retries or budget overrun, `Bad` on terminal rate-limit fault), and compact `FacetEvent::Delta` otherwise.
3. Add a `#![no_std]` + `alloc` `InferenceFacetProjectionPort` contract in `fabric-ports`, expose `FabricApp::project_inference_facets`, and wire `fabric facets project-turn` in `fabric-cli` so external harnesses can verify wire parity over stdout pipes.
4. Extend `HexCoreStage` in `fabric-graph` with optional serde-defaulted inference fields (`provider`, `model`, `service_tier`, `cache_hit_bps`, `ttft_ms`, `capacity_retries`, `total_overhead_us`, `fast_path_within_budget`, `embedding_dims`), ingesting both `inference.*` conventions and flat `hexcore.turn` log keys.

## Alternatives Considered

- **Separate inference UI schema:** Rejected. Reusing `fabric.facets.v1` preserves one layout/motion contract shared across every runtime and renderer.
- **Mutate core `StoredObservation` wire format:** Rejected. All attributes fit cleanly inside existing bounded `json_log` and `metric` payloads with zero wire-version churn.

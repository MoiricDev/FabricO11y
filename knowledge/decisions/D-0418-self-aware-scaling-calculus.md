# D-0418 · Self-Aware Scaling Calculus and Environment-Derived Budgets

## Context

`fabric-server` previously applied the same fixed budgets on every host: a `256 MiB` query memory pool, a `512 KiB` SQLite page cache, `UNCOMPRESSED` `512`-row Parquet projection groups, and a `25 ms` projector quiet window. Those defaults waste RAM and I/O bandwidth on a `32 GiB` NVMe workstation while risking memory pressure and write-IOPS saturation on a `952 MiB` `e2-micro` VM backed by `pd-standard` disk. Operators also lacked a runtime mechanism that converts measured resource ceilings into named bottlenecks and concrete scaling actions, and lacked a written boundary separating vertical scaling from justified distributed computation.

## Decision

1. **Derive runtime budgets from the host envelope (`fabric_core::scaling::ResourceBudget`).** On startup, after ensuring storage and projection directories exist, `fabric-server` probes the tightest finite Linux cgroup v2 memory and CPU limits (with host-cgroupns root fallback for containers), host RAM and parallelism, and backing storage rotational tier through `fabric::resources`. A pure Sans-I/O derivation sizes the query memory pool (`clamp(M_eff / 4, 32 MiB, 4 GiB)`), SQLite page cache (`clamp(M_eff / 128, 512 KiB, 32 MiB)`), Parquet ZSTD compression level (`1` on constrained hosts, `3` when CPU is at least `8` cores and effective RAM is at least `8 GiB`), row-group target (`2,048` to `8,192` rows, matching the `8,192`-row apply ceiling), worker count (`clamp(2 * C_eff, 2, 16)`, applied to `ConnectionWorkerPool`), and projector flush interval (`2,000 ms` on rotational or standard block disks, `1,000 ms` on solid-state or unknown devices, while keeping the foreground quiet window fixed at `25 ms`). Explicit operator configuration and `admission-kernel` custody invariants from D-0011 remain authoritative.
2. **Run a deterministic scaling calculus (`fabric_core::scaling::CalculusTracker`).** At startup and every `15 s`, `fabric-server` evaluates pure integer and basis-point checks over cgroup working-set memory, Linux Pressure Stall Information (`memory`, `io`, `cpu`), `/proc/stat` hypervisor steal-time attribution, open descriptors (counted via `RawDir` `getdents64`), canonical SQLite spendable quota (`max_page_count * page_size`) and Parquet projection quotas, `manifest.json` cap ratio, small-segment fragmentation, backing-volume free space (summing remaining quotas when canonical and projection share one device), self-telemetry-filtered projection lag, connection pool saturation, multi-origin fan-in pressure, and cold-history burst candidates. Linear burn-rate math estimates time to exhaustion (`eta_seconds`) when usage rises monotonically. Last-known storage samples persist across `try_lock()` contention so busy queries never trigger false recoveries or wipe cooldowns. Consecutive-sample hysteresis gates both initial warnings and non-immediate warning-to-critical escalations, paired with a `300 s` per-issue cooldown and recovery notices. Each emitted line sanitizes control sequences, names the issue, measured value, ceiling, and recommended measure, and mirrors to self-telemetry when enabled.
3. **Scale vertically first and recommend distribution only for physical walls.** Single-authority storage handles ordinary ingest and analytical scans without Raft or sharded write consensus. The calculus recommends distributed measures only when vertical capacity cannot solve the bottleneck:
   - **Disaster recovery and zone loss.** Pair content-addressed object-store snapshots with standby restore, or dual-target `Spindle` forwarding when zero recovery point loss is required.
   - **Data gravity and WAN fan-in.** Keep dense raw traces on edge-local `Spindle` projections, forward compact rollups centrally, and fan out read predicates on demand when eight or more origins saturate central I/O or ingest lag.
   - **Cold-history burst analytics.** Keep the collector small and dispatch stateless workers over immutable archived Parquet files instead of paying full time for a large VM to handle occasional sweeps.
   - **Trust and blast-radius isolation.** Separate independent authorities and unify them only at read time through scatter-gather queries.

## Alternatives Considered

- **Sharded write cluster with Raft consensus.** Rejected for standard ingest. Consensus multiplies split-brain failure modes, lock latency, and operating cost well below what one NVMe node absorbs.
- **Static per-host configuration templates.** Rejected. Hand-tuned templates drift whenever VM shapes, cgroup limits, or storage tiers change.
- **Floating-point thresholds with stateless per-tick warnings.** Rejected. Floating-point rounding undermines deterministic verification, and stateless alerts flood `journald` during transient one-tick spikes.

## Consequences

- Advisories are strictly read-only. The calculus never restarts services, changes quotas, or deletes canonical custody records.
- No third-party crates enter the workspace. `fabric-server` adds an internal path dependency on `fabric-core` while preserving `fabric-core`'s `#![forbid(unsafe_code)]` and Sans-I/O purity rules.
- `Projection::open` keeps its uncompressed `512`-row defaults for direct callers and quota-boundary tests, while `fabric-server` opts into `ProjectionTuning::from_budget`.
- Fragmentation and manifest-cap warnings surface before quota lockouts, giving operators early signal to compact segments or adopt rolling TTL pruning gated on off-host snapshot custody.
- `fabric-server` readiness output gains a `scaling_budget` field alongside existing resource fields, and `stderr` records the boot budget summary and advisory transitions.

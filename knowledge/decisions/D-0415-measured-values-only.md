# D-0415 · Measured Values Only, Whole-Host Coverage, and Cheaper Ticks

## Context

A review of the shipped CLI on 2026-12-27 found several places where output misled its reader:

- `fabric tui` always rendered a fixed demonstration snapshot, with invented nodes, latencies, and trace identifiers, and nothing on screen said so.
- The collector read processes only from five systemd slices. On a host without them, `fabric blame memory` printed an empty table and exited successfully. Over 320 processes, it kept the lowest PIDs and reported no truncation.
- `fabric query --table` kept the first seven columns in alphabetical order, which dropped `value` from metrics, and printed 50 rows under a header that counted all of them.

The same review measured two avoidable costs. Each collection tick made about 28 `fsync`/`fdatasync` calls, mostly for ancestor directories that were already durable and for four redb tables that nothing read. Queries decoded every row group in range even when footer statistics ruled it out.

## Decision

1. The TUI shows measured values. A signal without a source is marked `NO DATA` with the reason. Demonstration values require `--demo` and are labelled on every tier.
2. Process discovery covers all user-space processes through `/proc`. The sampling cap ranks by resident memory after agent and Fabric slices, and `HostSnapshot.processes_total` exposes what was left out.
3. Query tables print every returned row, keep schema order, and name the columns they omit for being blank.
4. Row groups are pruned from Parquet footer statistics. Missing, deprecated, or mistyped statistics never prune.
5. The `entities`, `adj_out`, `adj_in`, and `units` redb tables are retired. The next catalog commit deletes them from existing catalogs.
6. The collector replaces `live_state.json` every tick and commits the redb catalog every 60 seconds and at shutdown.
7. A directory entry is synced once per process for each path, device, and inode. A recreated directory is synced again.

## Alternatives Considered

- **Keep the demo as a fallback when no data exists:** Rejected. A plausible wrong number is worse than a blank panel.
- **Raise or remove the process cap:** Rejected. Sampling cost has to stay inside the collector CPU quota.
- **Stop syncing the live state mirror:** Deferred. It would remove most of the remaining per-tick syncs, but existing tests require mirror sync failures to surface.

## Consequences

- In the review container, sync calls fell from about 28 to 7 per tick.
- If a crash also loses the mirror, the catalog fallback can be up to one flush interval old. Telemetry rows are unaffected.
- The JSON from `fabric tui --format json` changed: snapshots carry `source`, spans carry `status` and `is_error` instead of `status_code`, and GPU readings can be null.
- Model quality and release comparison panels stay blank until a collector supplies those signals.

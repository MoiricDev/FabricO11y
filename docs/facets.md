# Facets: Plugging a Model Runtime Into the Dashboard

A runtime describes its model as a short list of facets. Fabric chooses the instruments, the layout, and the motion. The runtime never sends coordinates, colors, or widgets, so describing a model is all it takes to get a dashboard for it.

## Quick Start

```sh
fabric facets example | fabric facets feed
fabric tui --interactive --model
```

A runtime keeps one `fabric facets feed` process open and writes one JSON object per line to it. The first line for a model is a snapshot:

```json
{"schema":"fabric.facets.v1","model":"my-model","at_ms":1798480000000,"facets":[{"id":"tokens","label":"writing","value":143,"unit":"tok/s","hero":true,"usual":140},{"id":"running","label":"requests running","value":6,"max":16},{"id":"first","label":"first token","value":0.38,"unit":"s","usual":0.4}]}
```

After that, a delta carries only the new values:

```json
{"model":"my-model","at_ms":1798480000500,"set":{"tokens":139,"running":7}}
```

Send a snapshot again whenever a facet appears, disappears, or changes its state or note. Any model that says nothing for 15 seconds is shown as quiet and stops moving, so repeat the values of an idle model every few seconds. A bad line is reported on stderr and skipped.

## Facet Fields

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | Stable name: letters, digits, `.`, `_`, or `-` |
| `label` | yes | What a person calls it, up to 32 characters |
| `value` | yes | The current reading |
| `unit` | no | `tok/s`, `s`, `ms`, `%`, `B`, `C`, or any short word. Empty means a count |
| `max` | no | The value that means full |
| `usual` | no | What is normal. Without it, the interactive page learns one from the readings it sees |
| `worse` | no | `high`, `low`, or `never`. Durations default to `high` and everything else to `never` |
| `state` | no | `ok`, `warn`, or `bad`. This verdict outranks anything Fabric works out |
| `note` | no | A sentence that explains the state |
| `hero` | no | Puts this facet at the center. The default is the first rate |
| `show` | no | `level`, `slots`, `queue`, `beat`, or `trace`, when the default is not wanted |

A set holds 1 to 24 facets and at most 64 KiB. `fabric facets check` reads one snapshot and says what is wrong with it.

## Projecting an Inference Turn

`fabric facets project-turn` reads one bounded JSON turn sample from stdin and prints a validated `fabric.facets.v1` snapshot with six ordered instruments (`tokens`, `ttft`, `kv_cache`, `context_pressure`, `retries`, `harness_overhead`):

```sh
printf '%s\n' '{"model":"my-model","provider":"fireworks","service_tier":"flex","at_ms":1798480000000,"tok_per_sec":142.5,"ttft_ms":210.0,"kv_cache_hit_pct":78.5,"zone2_pressure_pct":41.0,"capacity_retries":0,"harness_overhead_ms":1.8,"fast_path_within_budget":true,"rate_limit_fault":false}' \
  | fabric facets project-turn | fabric facets check
```

Capacity retries (`capacity_retries > 0`) escalate `retries` to `warn` with a diagnostic note; a terminal `rate_limit_fault` escalates it to `bad`. Exceeding the fast-path budget (`fast_path_within_budget: false`) escalates `harness_overhead` to `warn`.

## What Fabric Decides

| Facet | Instrument |
|---|---|
| The hero | The core, with a ring that shows it against its usual value or its limit |
| `s` or `ms` | A heartbeat that slows down as the wait gets longer |
| A count with a `max` of up to 32 | One light per place |
| Another value with a `max`, or `%` | A gauge |
| A count without a `max` | Things waiting in line |
| Anything else | A line through recent readings |

- **Attention:** four times the usual value, or a full gauge that is `worse: high`, counts as fully urgent. An urgent tile grows, turns red, and leads the headline.
- **Busy is not bad:** full slots or a full cache raise nothing unless the runtime says `worse: high` or sets a state.
- **Rest:** a rate of zero is a model at rest. A runtime that is stalled should say so with `state`.
- **Order:** tiles keep the order in which the runtime lists them, so nothing jumps around. When the screen is too small, the least urgent facets are left out and counted.
- **Motion:** readings glide to new values without overshooting, and the layout is solved from the gliding values. Tiles therefore resize smoothly and never overlap.

## Drawing It Somewhere Else

`fabric-core::facet` performs no I/O. `Physics` accepts sets and elapsed time and returns a `Scene`: a rectangle, instrument, pace, phase, and wording for each facet. The terminal page is one renderer of it. A browser or desktop view can use the same code, or read a solved still scene in pixels:

```sh
fabric facets scene my-model --width 1280 --height 720
```

The current facets of each model are stored in `facets/<model>.json` under the data directory. A runtime may also replace that file itself, by writing a temporary file next to it and renaming it.

# D-0417 · Model Facets and Solved Layout

## Context

The owner runs a custom model runtime and wants a page for the running model that is generated from what matters to it. Another agent will connect the runtime. The dashboard should therefore be a pluggable interface, similar in spirit to event-based agent interfaces, with layout and motion solved ahead of time. The owner also asked for the home view with the gardener to stay, on level ground.

## Decision

1. A runtime describes its model with facets (`fabric.facets.v1`): what each value is, its unit, its limit, what is usual, and an optional verdict. It sends no layout, color, or widget.
2. Updates are JSON lines that carry a snapshot or a delta. A delta applies whole or not at all.
3. `fabric-core::facet` chooses instruments, solves the layout, and paces the motion without I/O. Terminal and other renderers share it.
4. Readings glide on an exactly solved critically damped spring, and the layout is solved again from the gliding values. This keeps every frame free of overlap at any frame rate.
5. Position never depends on readings. Urgency changes size and color.
6. High utilization is not trouble unless the runtime says that high is worse.
7. Current facets are one small file per model, replaced atomically without a sync. The page works with or without the collector daemon.
8. The planet's ground is level, because a gentle curve turns into stairs on a terminal's grid. Round instruments blend their edges instead.

## Alternatives Considered

- **Let the runtime send panels and positions:** Rejected. Every producer would have to solve layout again, and results would differ.
- **Send facets through the collector daemon:** Deferred. It would add a write path to the daemon for values that only a viewer needs. History in the metric store would be a reason to add it.
- **Sort tiles by urgency:** Rejected. Tiles would trade places while someone reads them.
- **Scrape the metrics endpoints of known model servers:** Not needed for a custom runtime.

## Consequences

- Facets have no stored history. The page keeps the last 120 readings it saw, and a learned usual value restarts with the page.
- Any process that can write the data directory can describe a model.
- A runtime must speak at least every 15 seconds, or its model is shown as quiet.
- In the development container, the model page with everything moving measured 1.6% of one core at 160x45 and 0.5% at 80x24, and nothing measurable while unfocused. That is more than the planet, because round instruments change more cells.

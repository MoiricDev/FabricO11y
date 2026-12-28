# D-0416 · Planet Home View and Idle Cost

## Context

The owner runs FabricO11y on a personal inference server and asked for a dashboard that is fun to look at, takes after kennedy.mosoti.dev, and stays out of the way of inference. The existing panels used a generic palette. Reviewing a first version drawn in Braille outlines, the owner found the drawings ugly and asked for models of system components that each move with their own telemetry, plus a floating terminal that gives informed answers or opens a better dashboard. The interactive loop woke ten times a second, started `stty` for every frame, rewrote the whole screen, and fetched the full 15-minute metric window from the daemon every two seconds. The collector started `systemctl` on every tick.

## Decision

1. `fabric tui` opens on a home view: a planet of pixel-art models, one for each measured part of the host, tended by the gardener from the site. Half-block characters give two square pixels per cell in any truecolor terminal. `--tier` still selects the panels, and the frozen Tier 0 contract is unchanged.
2. Appearance carries state. Each model is a gauge: a tank fills to the level of its filesystem, and lit chip tiles are the busy share of the CPUs. A worried face is a crossed threshold, and closed eyes mean nothing reports. The gardener naps only when no threshold is crossed and the collector is running.
3. High GPU utilization and full VRAM are normal for an inference server and are never trouble. GPU temperature is, from 90 degrees Celsius.
4. Motion is a measurement. Each model steps on its own clock, set by its own reading, at most eight times a second. A part that does no work does not move and causes no wake-up. All motion stops while the terminal is unfocused, while another view is open, or after `p`.
5. The collector records cumulative CPU ticks and physical disk bytes (`host.cpu.*_ticks`, `host.disk.*_bytes`). Readers derive rates from two points.
6. The floating terminal matches words in a question to readings and says when it does not know. It never guesses, and it does not call a language model.
7. A dashboard of large charts and program rankings shows only what this host measured. The existing panel tiers stay available.
8. The palette is the site's night theme. The accent color marks whatever is active or needs a look.
9. Charts start at zero and use the signal's natural limit as full scale, so a small change looks small. Each bar keeps its highest sample, so a short burst still shows.
10. The interactive loop sleeps until a key, a new sample, or the next step. It holds its own metric window, draws only changed cells, and slows down while unfocused. The collector reuses one `systemctl` listing for 15 seconds.

## Alternatives Considered

- **Animate the scene continuously, as the site does:** Rejected. Decorative motion would cost CPU on a machine whose job is inference, and it would say nothing about the machine.
- **Curve the planet's ground:** Superseded by [D-0417](D-0417-model-facets.md). A gentle curve turns into stairs on a terminal's grid.
- **Terminal image protocols:** Rejected. They draw smoother art, but only in some terminals, and each frame would resend whole images.
- **Answer questions with a local model:** Deferred. It would add load to the inference server being watched.
- **Stop refreshing when unfocused:** Rejected. A dashboard on a second monitor is visible without focus.
- **Read NVIDIA statistics by starting `nvidia-smi` each tick:** Rejected. It adds a process and a driver call per sample. NVIDIA cards therefore show as asleep until a cheaper source is chosen.

## Consequences

- A failed systemd unit can take up to 15 seconds longer to appear.
- With every model at full speed, the open dashboard measured 60 ms of CPU over 20 seconds in the development container.
- A model whose process is replaced starts moving again only after two samples.
- Panel telemetry gained an optional `scale_max` field.
- Model servers are recognized by program name from a fixed list.

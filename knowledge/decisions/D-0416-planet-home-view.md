# D-0416 · Planet Home View and Idle Cost

## Context

The owner runs FabricO11y on a personal inference server and asked for a dashboard that is fun to look at, takes after kennedy.mosoti.dev, and stays out of the way of inference. The existing panels used a generic palette. The interactive loop woke ten times a second, started `stty` for every frame, rewrote the whole screen, and fetched the full 15-minute metric window from the daemon every two seconds. The collector started `systemctl` on every tick.

## Decision

1. `fabric tui` opens on a home view: a planet where each server is a measured part of the host, tended by the gardener from the site. `--tier` still selects the panels, and the frozen Tier 0 contract is unchanged.
2. Appearance carries state. Lamps are a gauge, a worried face is a crossed threshold, and closed eyes mean nothing reports. The gardener naps only when no threshold is crossed and the collector is running.
3. High GPU utilization and full VRAM are normal for an inference server and are never trouble. GPU temperature is, from 90 degrees Celsius.
4. Nothing animates. The picture changes only when a new sample does.
5. The palette is the site's night theme. The accent color marks whatever is active or needs a look.
6. Charts start at zero and use the signal's natural limit as full scale, so a small change looks small.
7. The interactive loop holds its own metric window, draws only changed cells, and slows down while unfocused. The collector reuses one `systemctl` listing for 15 seconds.

## Alternatives Considered

- **Animate the scene as the site does:** Rejected. Continuous redraws would cost CPU on a machine whose job is inference.
- **Stop refreshing when unfocused:** Rejected. A dashboard on a second monitor is visible without focus.
- **Read NVIDIA statistics by starting `nvidia-smi` each tick:** Rejected. It adds a process and a driver call per sample. NVIDIA cards therefore show as asleep until a cheaper source is chosen.

## Consequences

- A failed systemd unit can take up to 15 seconds longer to appear.
- Panel telemetry gained an optional `scale_max` field.
- Model servers are recognized by program name from a fixed list.

#![forbid(unsafe_code)]
//! Gives every server its own clock, driven by its own reading.
//!
//! A server that does nothing never moves, so an idle machine costs no redraws. Steps land on a
//! shared tick, which keeps ten busy servers from waking the process ten times as often as one.

use super::world::World;
use std::collections::HashMap;
use std::time::Duration;

/// The fastest any server moves: eight steps a second.
pub const TICK: Duration = Duration::from_millis(125);
/// The slowest a moving server moves, in ticks.
const SLOWEST: u64 = 16;

#[derive(Debug, Clone, Copy)]
struct Clock {
    phase: u32,
    due: u64,
    every: u64,
}

#[derive(Debug, Default)]
pub struct Motion {
    clocks: HashMap<String, Clock>,
}

/// Ticks between two steps, or `None` for a server at rest.
fn ticks_per_step(motion: u8) -> Option<u64> {
    (motion > 0).then(|| (100 / u64::from(motion)).clamp(1, SLOWEST))
}

impl Motion {
    /// How many steps this server has taken.
    #[must_use]
    pub fn phase(&self, name: &str) -> u32 {
        self.clocks.get(name).map_or(0, |c| c.phase)
    }

    /// Takes in new readings. Servers keep their place, so a change of pace never makes one jump.
    pub fn retune(&mut self, world: &World, tick: u64) {
        let mut before = std::mem::take(&mut self.clocks);
        for s in &world.servers {
            let old = before.remove(&s.name);
            let phase = old.map_or(0, |c| c.phase);
            let (due, every) = match ticks_per_step(s.motion) {
                Some(every) => (old.map_or(tick + every, |c| c.due.min(tick + every)), every),
                None => (u64::MAX, 0),
            };
            self.clocks
                .insert(s.name.clone(), Clock { phase, due, every });
        }
    }

    /// Moves every server that is due. Returns whether anything moved.
    pub fn advance(&mut self, tick: u64) -> bool {
        let mut moved = false;
        for c in self.clocks.values_mut().filter(|c| c.due <= tick) {
            c.phase = c.phase.wrapping_add(1);
            // A late wake-up skips steps instead of rushing through them.
            c.due = tick + c.every;
            moved = true;
        }
        moved
    }

    /// The tick of the next step, or `None` while everything rests.
    #[must_use]
    pub fn next(&self) -> Option<u64> {
        self.clocks
            .values()
            .map(|c| c.due)
            .min()
            .filter(|due| *due != u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::world::Server;

    fn world(motions: &[(&str, u8)]) -> World {
        World {
            servers: motions
                .iter()
                .map(|(name, motion)| Server {
                    name: (*name).into(),
                    motion: *motion,
                    ..Server::default()
                })
                .collect(),
            ..World::default()
        }
    }

    #[test]
    fn each_server_moves_at_its_own_pace_and_idle_ones_never_do() {
        let mut motion = Motion::default();
        motion.retune(&world(&[("busy", 100), ("half", 50), ("idle", 0)]), 0);
        for tick in 1..=8 {
            motion.advance(tick);
        }
        assert_eq!(["busy", "half", "idle"].map(|n| motion.phase(n)), [8, 4, 0]);
    }

    #[test]
    fn a_machine_at_rest_asks_for_no_wakeups_and_keeps_its_place() {
        let mut motion = Motion::default();
        motion.retune(&world(&[("gpu", 100)]), 0);
        motion.advance(1);
        assert_eq!(motion.next(), Some(2));
        motion.retune(&world(&[("gpu", 0)]), 1);
        assert!(!motion.advance(1_000));
        assert_eq!((motion.next(), motion.phase("gpu")), (None, 1));
    }

    #[test]
    fn a_late_wakeup_takes_one_step() {
        let mut motion = Motion::default();
        motion.retune(&world(&[("gpu", 100)]), 0);
        motion.advance(500);
        assert_eq!((motion.phase("gpu"), motion.next()), (1, Some(501)));
    }
}

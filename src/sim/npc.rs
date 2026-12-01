//! A wandering NPC.
//!
//! Like `FighterState::step`, `NpcState::step` touches only itself and the
//! terrain, so it stays deterministic. Anything involving a fighter (the NPC
//! getting hit, the NPC bumping a fighter) lives in `resolve_npc_combat`,
//! which the arena calls once per tick after stepping everyone.

use serde::{Deserialize, Serialize};

use super::fighter::{FighterState, Rect};
use super::terrain::Terrain;
use super::{LEVEL_LEN, TICK_SECONDS, ticks};

pub const NPC_WIDTH: f32 = 36.0;
pub const NPC_HEIGHT: f32 = 72.0;
pub const NPC_WALK_SPEED: f32 = 90.0;
pub const NPC_PANIC_SPEED: f32 = 280.0;

/// How long the panic lasts. Another hit while panicking restarts the timer.
const PANIC_TICKS: u16 = ticks(10.0);

const MAX_STEP_UP: f32 = 20.0;
const MAX_STEP_DOWN: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NpcMode {
    Wandering,
    Panicking { ticks_left: u16 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NpcState {
    /// Center of the collision box.
    pub x: f32,
    pub y: f32,
    /// -1.0 walking left, 1.0 walking right.
    pub dir: f32,
    pub mode: NpcMode,
}

impl NpcState {
    /// Not standing on anything yet; `settle` puts it on the ground.
    pub fn at(x: f32) -> Self {
        Self {
            x,
            y: 0.0,
            dir: 1.0,
            mode: NpcMode::Wandering,
        }
    }

    /// Stand on the highest ground under `self.x`.
    pub fn settle(&mut self, terrain: &Terrain) {
        if let Some(top) = ground_at(self.x, f32::MAX, terrain) {
            self.y = top + NPC_HEIGHT / 2.0;
        }
    }

    pub fn step(&mut self, terrain: &Terrain, min_x: f32, max_x: f32) {
        if let NpcMode::Panicking { ticks_left } = self.mode {
            self.mode = if ticks_left <= 1 {
                NpcMode::Wandering
            } else {
                NpcMode::Panicking {
                    ticks_left: ticks_left - 1,
                }
            };
        }

        // The screen changed under us (the window jumped). Hop back inside.
        if self.x < min_x || self.x > max_x {
            self.x = (min_x + max_x) / 2.0;
            self.settle(terrain);
            return;
        }

        let half_w = NPC_WIDTH / 2.0;
        let half_h = NPC_HEIGHT / 2.0;
        let feet = self.y - half_h;

        let next_x = self.x + self.dir * self.speed() * TICK_SECONDS;
        let lead = next_x + self.dir * half_w;

        // level edge, or the edge of the screen
        let out_of_bounds = lead < min_x || lead > max_x;
        if out_of_bounds || (!terrain.endless && lead.abs() >= LEVEL_LEN / 2.0) {
            self.dir = -self.dir;
            return;
        }

        // wall: something too tall to step onto, in front of us
        let wall = terrain.blocks.iter().any(|b| {
            lead >= b.left()
                && lead <= b.right()
                && b.top() > feet + MAX_STEP_UP
                && b.bottom() < self.y + half_h
        });

        // ledge: no ground ahead, or a drop bigger than we'll step down
        let ledge = match ground_at(lead, feet, terrain) {
            Some(top) => top < feet - MAX_STEP_DOWN,
            None => true,
        };

        if wall || ledge {
            self.dir = -self.dir;
            return;
        }

        self.x = next_x;
        // follow the ground, so hills and steps keep the NPC planted
        if let Some(top) = ground_at(self.x, feet, terrain) {
            self.y = top + half_h;
        }
    }

    // keep the old one for places that do have a terrain handy
    pub fn new(x: f32, terrain: &Terrain) -> Self {
        let mut npc = Self::at(x);
        npc.settle(terrain);
        npc
    }

    pub fn is_panicking(&self) -> bool {
        matches!(self.mode, NpcMode::Panicking { .. })
    }

    pub fn speed(&self) -> f32 {
        if self.is_panicking() {
            NPC_PANIC_SPEED
        } else {
            NPC_WALK_SPEED
        }
    }

    pub fn body(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: NPC_WIDTH,
            height: NPC_HEIGHT,
        }
    }

    /// Something attacked the NPC: panic, and bolt away from the attacker.
    pub fn on_hit(&mut self, attacker_x: f32) {
        self.dir = if self.x >= attacker_x { 1.0 } else { -1.0 };
        self.mode = NpcMode::Panicking {
            ticks_left: PANIC_TICKS,
        };
    }
}

/// Top of the highest block under `x` that's at most `MAX_STEP_UP` above
/// `feet`. None if there is nothing to stand on.
fn ground_at(x: f32, feet: f32, terrain: &Terrain) -> Option<f32> {
    terrain
        .blocks
        .iter()
        .filter(|b| x >= b.left() && x <= b.right() && b.top() <= feet + MAX_STEP_UP)
        .map(|b| b.top())
        .fold(None, |best, top| match best {
            Some(b) if b >= top => Some(b),
            _ => Some(top),
        })
}

/// Everything between the NPC and the fighters, for one tick:
///  1. a fighter's attack hitbox touching the NPC sends it into a panic
///  2. the NPC touching a fighter stuns and knocks them back
pub fn resolve_npc_combat(npc: &mut NpcState, fighters: &mut [FighterState]) {
    for fighter in fighters.iter_mut() {
        if fighter.is_dead() {
            continue;
        }

        // ---- fighter hits NPC (each attack lands at most once)
        if !fighter.attack_has_hit {
            if let Some(hitbox) = fighter.attack_hitbox() {
                if hitbox.overlaps(&npc.body()) {
                    fighter.attack_has_hit = true;
                    npc.on_hit(fighter.x);
                }
            }
        }

        // ---- NPC bumps fighter
        if npc.is_panicking() && fighter.hitstun == 0 && fighter.body().overlaps(&npc.body()) {
            let away = if fighter.x >= npc.x { 1.0 } else { -1.0 };
            fighter.knock_back(away);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::terrain::Block;
    use crate::sim::{GROUND_THICKNESS, GROUND_Y};

    fn small_platform() -> Terrain {
        Terrain {
            blocks: vec![Block {
                x: 0.0,
                y: GROUND_Y,
                width: 200.0,
                height: GROUND_THICKNESS,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn never_walks_off_a_platform() {
        let terrain = small_platform();
        let mut npc = NpcState::new(0.0, &terrain);
        for _ in 0..2000 {
            npc.step(&terrain, -1.0e9, 1.0e9);
            assert!(npc.x.abs() <= 100.0, "walked off at x = {}", npc.x);
        }
    }

    #[test]
    fn panic_is_faster_and_wears_off() {
        let terrain = small_platform();
        let mut npc = NpcState::new(0.0, &terrain);
        npc.on_hit(-50.0);
        assert!(npc.is_panicking());
        assert_eq!(npc.speed(), NPC_PANIC_SPEED);
        assert_eq!(npc.dir, 1.0); // ran away from the attacker

        for _ in 0..PANIC_TICKS {
            npc.step(&terrain, -1.0e9, 1.0e9);
        }
        assert_eq!(npc.mode, NpcMode::Wandering);
        assert_eq!(npc.speed(), NPC_WALK_SPEED);
    }
}

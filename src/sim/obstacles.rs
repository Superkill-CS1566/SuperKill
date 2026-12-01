//! Obstacles on the noise level: solid objects placed on the ground from the
//! level's seed. Boulders for now; lanterns, shrines and the like are new
//! `ObstacleKind`s.
//!
//! They're added to the terrain as ordinary blocks, so fighters, thrown swords,
//! and dropped weapons all collide with them without any change to that code.
//! The server and every client place them from the same terrain and seed, so
//! they always agree on where the obstacles are.
//!
//! Every screen of the noise level uses the same ground, so every screen has
//! the same obstacles; the drawing side gives each screen its own look.

use super::fighter::PlayerSide;
use super::terrain::{Block, Terrain, TerrainKind};
use super::LEVEL_LEN;

/// Every kind of obstacle. To add one (a lantern, a shrine), add a variant
/// here, give it a size below, and add it to ALL so it can be picked. The
/// drawing side then needs its sprite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObstacleKind {
    SmallBoulder,
    MediumBoulder,
    LargeBoulder,
}

impl ObstacleKind {
    /// The kinds placement chooses from, each equally likely.
    pub const ALL: [ObstacleKind; 3] = [
        ObstacleKind::SmallBoulder,
        ObstacleKind::MediumBoulder,
        ObstacleKind::LargeBoulder,
    ];

    /// Collision width and height: the size of each sprite, one world unit
    /// per pixel. Change these together with the art.
    pub fn size(self) -> (f32, f32) {
        match self {
            ObstacleKind::SmallBoulder => (54.0, 40.0),
            ObstacleKind::MediumBoulder => (88.0, 60.0),
            ObstacleKind::LargeBoulder => (125.0, 80.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Obstacle {
    pub kind: ObstacleKind,
    /// Where it is and how big, as the terrain block that's collided with.
    pub block: Block,
}

/// An obstacle is never placed where anything at its spot is higher than this.
/// The noise ground tops out around -180, so this keeps obstacles off floating
/// platforms — and out from under them, since a platform overhead is higher
/// too. Raise it only if the ground itself gets taller.
const MAX_BASE_Y: f32 = -170.0;
/// How uneven the ground under an obstacle may be. It sits on the lowest
/// part, and the higher ground in front covers its base.
const MAX_UNEVENNESS: f32 = 20.0;
/// Kept clear around each fighter's spawn mark, beyond the obstacle's own half
/// width, so nobody starts or respawns inside a rock.
const SPAWN_CLEAR: f32 = 80.0;
/// Kept clear at each end of the level, where fighters enter a new screen.
const CLEAR_EDGE: f32 = 180.0;
/// Space between neighbouring obstacles, edge to edge.
const MIN_GAP: f32 = 100.0;
/// How many obstacles a level aims for, picked at random in this range. A
/// bumpy level can end up with fewer, if there aren't enough good spots.
const MIN_COUNT: usize = 1;
const MAX_COUNT: usize = 5;
/// Random spots tried before giving up.
const ATTEMPTS: usize = 80;
/// How finely the ground under a candidate is checked.
const SAMPLE_STEP: f32 = 10.0;
/// Mixed into the seed so obstacles don't follow the same random numbers as
/// anything else made from it.
const SALT: u64 = 0xB0_0D1E_5EED;

/// The obstacles for a level: some only for the noise level, none otherwise.
/// Pass the terrain as generated, before any obstacles are added to it. The
/// same seed always gives the same obstacles.
pub fn obstacles(level: TerrainKind, terrain: &Terrain, seed: u64) -> Vec<Obstacle> {
    if level != TerrainKind::Noise {
        return Vec::new();
    }
    place(terrain, seed)
}

/// The terrain with its obstacles added as blocks. For the server, which only
/// needs to collide with them.
pub fn with_obstacles(level: TerrainKind, mut terrain: Terrain, seed: u64) -> Terrain {
    for obstacle in obstacles(level, &terrain, seed) {
        terrain.blocks.push(obstacle.block);
    }
    terrain
}

// A random number of obstacles of random kinds, at random spots anywhere
// between the level's ends — skipping spawn marks, spots too close to another
// obstacle, and ground that won't hold one.
fn place(terrain: &Terrain, seed: u64) -> Vec<Obstacle> {
    let mut rng = Rng(seed ^ SALT);
    let half_level = LEVEL_LEN / 2.0;
    let target = MIN_COUNT + rng.below(MAX_COUNT - MIN_COUNT + 1);
    let spawn_marks = [PlayerSide::Left.spawn_x(), PlayerSide::Right.spawn_x()];
    let mut placed: Vec<Obstacle> = Vec::new();

    for _ in 0..ATTEMPTS {
        if placed.len() >= target {
            break;
        }
        let kind = ObstacleKind::ALL[rng.below(ObstacleKind::ALL.len())];
        let (width, _) = kind.size();

        // anywhere between the clear ends, with the whole obstacle inside them
        let low = -half_level + CLEAR_EDGE + width / 2.0;
        let high = half_level - CLEAR_EDGE - width / 2.0;
        let x = low + rng.unit() * (high - low);

        let on_a_spawn = spawn_marks
            .iter()
            .any(|mark| (x - mark).abs() < width / 2.0 + SPAWN_CLEAR);
        let crowded = placed
            .iter()
            .any(|o| (o.block.x - x).abs() < (o.block.width + width) / 2.0 + MIN_GAP);
        if on_a_spawn || crowded {
            continue;
        }

        let Some(base) = footing(terrain, x, width) else {
            continue;
        };
        placed.push(obstacle_at(kind, x, base));
    }

    placed
}

fn obstacle_at(kind: ObstacleKind, x: f32, base: f32) -> Obstacle {
    let (width, height) = kind.size();
    Obstacle {
        kind,
        block: Block {
            x,
            y: base + height / 2.0,
            width,
            height,
        },
    }
}

// Where an obstacle `width` wide centered on `x` would sit: the lowest ground
// under it. None if anything there is too high (a platform, or ground under
// one), if there's a gap with no ground, or if the ground is too uneven.
fn footing(terrain: &Terrain, x: f32, width: f32) -> Option<f32> {
    let left = x - width / 2.0 + 1.0;
    let right = x + width / 2.0 - 1.0;

    let mut lowest = f32::MAX;
    let mut highest = f32::MIN;
    let mut sample = left;
    loop {
        // the highest surface at this spot. With nothing above it to prefer,
        // a gap returns f32::MAX, which fails the height check below.
        let top = terrain.surface_below(sample, f32::MAX);
        lowest = lowest.min(top);
        highest = highest.max(top);

        if sample >= right {
            break;
        }
        sample = (sample + SAMPLE_STEP).min(right);
    }

    if highest > MAX_BASE_Y || highest - lowest > MAX_UNEVENNESS {
        return None;
    }
    Some(lowest)
}

/// A small, fixed random number generator (SplitMix64). The same seed gives
/// the same numbers on every machine, which is what keeps the server and the
/// clients' obstacles identical.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From 0 up to (not including) 1.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// From 0 up to (not including) `n`.
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_noise_level_gets_obstacles() {
        let terrain = Terrain::flat();
        for level in [TerrainKind::Flat, TerrainKind::Maze, TerrainKind::NoiseEndless] {
            assert!(obstacles(level, &terrain, 1).is_empty());
        }
    }

    #[test]
    fn obstacles_stay_clear_of_spawns_edges_and_each_other_on_the_ground() {
        let terrain = Terrain::flat();
        let ground_top = terrain.blocks[0].top();

        for seed in 0..50 {
            let placed = place(&terrain, seed);
            assert!(!placed.is_empty() && placed.len() <= MAX_COUNT, "seed {seed}");

            for (i, obstacle) in placed.iter().enumerate() {
                let block = obstacle.block;
                assert!(block.left() >= -LEVEL_LEN / 2.0 + CLEAR_EDGE - 0.01);
                assert!(block.right() <= LEVEL_LEN / 2.0 - CLEAR_EDGE + 0.01);
                assert!((block.bottom() - ground_top).abs() < 0.01);
                for mark in [PlayerSide::Left.spawn_x(), PlayerSide::Right.spawn_x()] {
                    assert!((block.x - mark).abs() >= block.width / 2.0 + SPAWN_CLEAR - 0.01);
                }
                for other in &placed[i + 1..] {
                    let gap = (other.block.x - block.x).abs() - (other.block.width + block.width) / 2.0;
                    assert!(gap >= MIN_GAP - 0.01);
                }
            }
        }
    }

    #[test]
    fn different_seeds_give_different_layouts() {
        let terrain = Terrain::flat();
        let first = place(&terrain, 1);
        assert!((2..20).any(|seed| place(&terrain, seed) != first));
        // and the count varies too
        let counts: std::collections::HashSet<usize> =
            (0..50).map(|seed| place(&terrain, seed).len()).collect();
        assert!(counts.len() > 1);
    }

    #[test]
    fn nothing_spawns_on_or_under_something_high() {
        let mut terrain = Terrain::flat();
        // a long platform in the air over the whole level
        terrain.blocks.push(Block {
            x: 0.0,
            y: 0.0,
            width: LEVEL_LEN,
            height: 20.0,
        });
        assert!(place(&terrain, 1).is_empty());
    }

    #[test]
    fn the_same_seed_gives_the_same_obstacles() {
        let terrain = Terrain::flat();
        assert_eq!(place(&terrain, 7), place(&terrain, 7));
    }

    #[test]
    fn with_obstacles_adds_them_as_blocks() {
        let terrain = Terrain::flat();
        let before = terrain.blocks.len();
        let expected = place(&terrain, 1).len();
        let after = with_obstacles(TerrainKind::Noise, terrain, 1);
        assert_eq!(after.blocks.len(), before + expected);
    }
}
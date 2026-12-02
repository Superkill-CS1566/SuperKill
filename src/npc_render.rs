//! Draws the wandering NPC from a texture atlas.
//!
//! The simulation (`sim/npc.rs`) knows nothing about this. The animation frame
//! and facing are worked out each frame from `NpcState`, so nothing new goes
//! into the sim and it stays deterministic.
//!
//! Atlas: `assets/sprites/npc/pixel_samurai.png`, 108x144 px, a 3x2 grid of
//! 36x72 cells. The art faces right.
//!
//!   row 0: walk   frames 0 1 2   (stand, passing, stride)
//!   row 1: panic  frames 3 4 5   (crouch, mid, stride, with the "!!")

use bevy::image::{ImageLoaderSettings, ImageSampler};
use bevy::prelude::*;

use crate::common::AppState;
use crate::game::Match;
use crate::loading::{LoadingAssets, despawn_with};
use crate::sim::npc::{NPC_HEIGHT, NPC_WIDTH, NpcState};

const ATLAS_PATH: &str = "sprites/npc/pixel_samurai.png";
const CELL_W: u32 = 54;
const CELL_H: u32 = 72;
const ATLAS_COLS: u32 = 3;
const ATLAS_ROWS: u32 = 2;

/// Draw order. Terrain is at z = 0 and the finish line at 0.5; change this if
/// the NPC needs to sit in front of or behind the fighters.
const NPC_Z: f32 = 0.2;

/// Order the frames play in. The middle frame is reused so the loop swings
/// back and forth instead of snapping from the last frame to the first.
const WALK_CYCLE: [usize; 4] = [0, 1, 2, 1];
const PANIC_CYCLE: [usize; 4] = [3, 4, 5, 4];

/// Ground distance covered per animation frame. Driving the animation by
/// distance walked (not by time) keeps the feet from sliding, and panicking
/// animates faster automatically because the NPC moves faster.
const WALK_STRIDE: f32 = 10.0;
const PANIC_STRIDE: f32 = 24.0;

/// A move bigger than this between two ticks is a teleport (the NPC hopping
/// back inside the screen) and is drawn as a jump, not a slide.
const SNAP_DISTANCE: f32 = 100.0;

pub struct NpcRenderPlugin;

impl Plugin for NpcRenderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ShowNpcHitbox>()
            .add_systems(Startup, load_npc_atlas)
            .add_systems(OnEnter(AppState::InGame), spawn_npc_sprite)
            .add_systems(
                Update,
                (
                    animate_npc,
                    toggle_hitbox,
                    draw_npc_debug.run_if(hitbox_visible),
                )
                    .run_if(in_state(AppState::InGame))
                    .run_if(resource_exists::<Match>),
            )
            .add_systems(OnExit(AppState::InGame), despawn_with::<NpcSprite>);
    }
}

#[derive(Component)]
struct NpcSprite;

#[derive(Resource)]
struct NpcAtlas {
    image: Handle<Image>,
    layout: Handle<TextureAtlasLayout>,
}

/// F3 shows the NPC's collision box.
#[derive(Resource, Default)]
struct ShowNpcHitbox(bool);

fn hitbox_visible(show: Res<ShowNpcHitbox>) -> bool {
    show.0
}

fn toggle_hitbox(keyboard: Res<ButtonInput<KeyCode>>, mut show: ResMut<ShowNpcHitbox>) {
    if keyboard.just_pressed(KeyCode::F3) {
        show.0 = !show.0;
    }
}

// ---------------------------------------------------------------- loading

fn load_npc_atlas(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut loading_assets: ResMut<LoadingAssets>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
) {
    // nearest-neighbour sampling, so the pixel art stays crisp
    let image: Handle<Image> = asset_server.load_builder().with_settings(
        |settings: &mut ImageLoaderSettings| {
            settings.sampler = ImageSampler::nearest();
        }
    ).load(ATLAS_PATH);
    loading_assets.0.push(image.clone().untyped()); // loading screen waits for it

    let layout = layouts.add(TextureAtlasLayout::from_grid(
        UVec2::new(CELL_W, CELL_H),
        ATLAS_COLS,
        ATLAS_ROWS,
        None,
        None,
    ));
    commands.insert_resource(NpcAtlas { image, layout });
}

fn spawn_npc_sprite(mut commands: Commands, atlas: Res<NpcAtlas>) {
    commands.spawn((
        Sprite {
            image: atlas.image.clone(),
            texture_atlas: Some(TextureAtlas {
                layout: atlas.layout.clone(),
                index: 0,
            }),
            // a cell is drawn at the collision box's size and centered on it
            custom_size: Some(Vec2::new(CELL_W as f32, CELL_H as f32)),
            ..default()
        },
        Transform::from_xyz(0.0, 0.0, NPC_Z),
        NpcSprite,
    ));
}

// ---------------------------------------------------------------- animation

/// Which atlas frame to show, and whether to mirror it. Pure, so it's easy
/// to test.
fn frame_for(npc: &NpcState) -> (usize, bool) {
    let (cycle, stride) = if npc.is_panicking() {
        (&PANIC_CYCLE, PANIC_STRIDE)
    } else {
        (&WALK_CYCLE, WALK_STRIDE)
    };
    let step = (npc.x / stride).floor() as i64;
    // rem_euclid so the cycle still advances correctly at negative x
    let i = step.rem_euclid(cycle.len() as i64) as usize;
    (cycle[i], npc.dir < 0.0) // the art faces right; flip when walking left
}

fn drawn_position(before: &NpcState, now: &NpcState, alpha: f32) -> Vec2 {
    let a = Vec2::new(before.x, before.y);
    let b = Vec2::new(now.x, now.y);
    if a.distance(b) > SNAP_DISTANCE {
        b
    } else {
        a.lerp(b, alpha)
    }
}

// The sim ticks at a fixed rate, but frames may come faster, so the sprite is
// drawn partway between the previous tick and the current one, like fighters.
fn animate_npc(
    game: Res<Match>,
    fixed_time: Res<Time<Fixed>>,
    mut sprite: Query<(&mut Sprite, &mut Transform), With<NpcSprite>>,
) {
    let Ok((mut sprite, mut transform)) = sprite.single_mut() else {
        return;
    };
    let npc = &game.state.npc;

    let pos = drawn_position(&game.previous.npc, npc, fixed_time.overstep_fraction());
    transform.translation.x = pos.x;
    transform.translation.y = pos.y;

    let (frame, flip_x) = frame_for(npc);
    if let Some(atlas) = &mut sprite.texture_atlas {
        atlas.index = frame;
    }
    sprite.flip_x = flip_x;
}

// ---------------------------------------------------------------- debug

// yellow while wandering, red while panicking
fn draw_npc_debug(game: Res<Match>, mut gizmos: Gizmos) {
    let npc = &game.state.npc;

    let color = if npc.is_panicking() {
        Color::srgb(1.0, 0.1, 0.1)
    } else {
        Color::srgb(1.0, 0.9, 0.2)
    };

    gizmos.rect_2d(
        Isometry2d::from_translation(Vec2::new(npc.x, npc.y)),
        Vec2::new(NPC_WIDTH, NPC_HEIGHT),
        color,
    );

    // a line showing which way it's heading
    gizmos.line_2d(
        Vec2::new(npc.x, npc.y),
        Vec2::new(npc.x + npc.dir * 30.0, npc.y),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::npc::NpcMode;

    fn npc_at(x: f32, dir: f32, mode: NpcMode) -> NpcState {
        NpcState { x, y: 0.0, dir, mode }
    }

    #[test]
    fn walk_and_panic_use_their_own_rows() {
        let (walk, _) = frame_for(&npc_at(0.0, 1.0, NpcMode::Wandering));
        let (panic, _) = frame_for(&npc_at(0.0, 1.0, NpcMode::Panicking { ticks_left: 5 }));
        assert!(walk < 3);
        assert!(panic >= 3);
    }

    #[test]
    fn flips_when_walking_left() {
        assert!(frame_for(&npc_at(0.0, -1.0, NpcMode::Wandering)).1);
        assert!(!frame_for(&npc_at(0.0, 1.0, NpcMode::Wandering)).1);
    }

    #[test]
    fn animation_advances_with_distance_even_at_negative_x() {
        let x = -3.0 * WALK_STRIDE;
        let (a, _) = frame_for(&npc_at(x, 1.0, NpcMode::Wandering));
        let (b, _) = frame_for(&npc_at(x + WALK_STRIDE, 1.0, NpcMode::Wandering));
        assert_ne!(a, b);
    }
}

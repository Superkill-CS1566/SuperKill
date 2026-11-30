//! Draws the noise level's obstacles, and adds them to the match's terrain so
//! the fighters here collide with them, just like the server's do.
//!
//! Nothing in the existing game code calls this: it waits for a new `Match`
//! to appear, adds the obstacles before the match's first step, and draws them.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::prelude::*;

use crate::common::AppState;
use crate::game::Match;
use crate::level_select::{LevelType, SelectedLevel};
use crate::loading::{despawn_with, LoadingAssets};
use crate::network::OnlineSession;
use crate::protocol::ONLINE_LEVEL;
use crate::sim::obstacles::{obstacles, ObstacleKind};
use crate::sim::{TerrainKind, DEFAULT_SEED, SCREEN_COUNT};

pub struct ObstaclePlugin;

impl Plugin for ObstaclePlugin {
    fn build(&self, app: &mut App) {
        // FixedFirst runs just before the fixed step each tick, so the
        // obstacles are in place before the match steps even once
        app.add_systems(Startup, load_obstacle_sprites)
            .add_systems(FixedFirst, add_obstacles.run_if(resource_added::<Match>))
            .add_systems(
                Update,
                match_screen_theme
                    .run_if(in_state(AppState::InGame))
                    .run_if(resource_exists::<Match>),
            )
            .add_systems(OnExit(AppState::InGame), despawn_with::<ObstacleSprite>);
    }
}

/// Which look a screen's obstacles have: each theme has its own sprite for
/// every kind of obstacle.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ObstacleTheme {
    Bamboo,
    Cherry,
}

/// One theme per screen, in the same order as `BG_PATHS` in game.rs. Sized
/// by SCREEN_COUNT, so this fails to compile if a screen is added or removed.
const SCREEN_THEMES: [ObstacleTheme; SCREEN_COUNT] = [
    ObstacleTheme::Bamboo, // bamboo forest
    ObstacleTheme::Bamboo, // bamboo mountains
    ObstacleTheme::Bamboo, // hills (start screen)
    ObstacleTheme::Cherry, // sakura peaks
    ObstacleTheme::Cherry, // cherry blossom forest
];

/// Just behind the ground (which is at 0), so where an obstacle sits on uneven
/// ground the higher columns cover its base. Fighters are at 1.
const OBSTACLE_Z: f32 = -0.1;

/// A drawn obstacle, and what kind it is.
#[derive(Component)]
struct ObstacleSprite(ObstacleKind);

/// The image file for each kind of obstacle in each theme, under assets/.
/// A new kind fails to compile until it has a file for every theme.
fn sprite_path(theme: ObstacleTheme, kind: ObstacleKind) -> &'static str {
    match (theme, kind) {
        (ObstacleTheme::Bamboo, ObstacleKind::SmallBoulder) => "sprites/tiles/bamboo_boulder_small.png",
        (ObstacleTheme::Bamboo, ObstacleKind::MediumBoulder) => "sprites/tiles/bamboo_boulder_medium.png",
        (ObstacleTheme::Bamboo, ObstacleKind::LargeBoulder) => "sprites/tiles/bamboo_boulder_large.png",
        (ObstacleTheme::Cherry, ObstacleKind::SmallBoulder) => "sprites/tiles/cherry_boulder_small.png",
        (ObstacleTheme::Cherry, ObstacleKind::MediumBoulder) => "sprites/tiles/cherry_boulder_medium.png",
        (ObstacleTheme::Cherry, ObstacleKind::LargeBoulder) => "sprites/tiles/cherry_boulder_large.png",
    }
}

/// Every obstacle sprite, loaded once at startup.
#[derive(Resource)]
struct ObstacleSprites(HashMap<(ObstacleTheme, ObstacleKind), Handle<Image>>);

impl ObstacleSprites {
    fn get(&self, theme: ObstacleTheme, kind: ObstacleKind) -> Handle<Image> {
        self.0[&(theme, kind)].clone()
    }
}

// Load every kind in every theme, and have the loading screen wait for them.
fn load_obstacle_sprites(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut loading_assets: ResMut<LoadingAssets>,
) {
    let mut sprites = HashMap::new();
    for theme in [ObstacleTheme::Bamboo, ObstacleTheme::Cherry] {
        for kind in ObstacleKind::ALL {
            let image: Handle<Image> = asset_server.load(sprite_path(theme, kind));
            loading_assets.0.push(image.clone().untyped());
            sprites.insert((theme, kind), image);
        }
    }
    commands.insert_resource(ObstacleSprites(sprites));
}

// Runs once per new match. Uses the same level choice as setup_game in
// game.rs, so it knows whether this is the noise level.
//
// Local play gets a fresh layout every match. Online, the server places its
// obstacles once from DEFAULT_SEED and never tells the clients a seed, so the
// clients must use that same seed to collide with the same rocks.
fn add_obstacles(
    mut commands: Commands,
    mut game: ResMut<Match>,
    sprites: Res<ObstacleSprites>,
    selected_level: Res<SelectedLevel>,
    online: Option<Res<OnlineSession>>,
) {
    let (level, seed) = if online.is_some() {
        (ONLINE_LEVEL, DEFAULT_SEED)
    } else if matches!(selected_level.0, LevelType::Noise) {
        (TerrainKind::Noise, fresh_seed())
    } else {
        return;
    };

    // placed from the terrain as generated, exactly as the server does it
    let placed = obstacles(level, &game.terrain, seed);
    let theme = SCREEN_THEMES[game.state.current_screen];

    for obstacle in placed {
        game.terrain.blocks.push(obstacle.block);
        let block = obstacle.block;
        commands.spawn((
            Sprite {
                image: sprites.get(theme, obstacle.kind),
                custom_size: Some(Vec2::new(block.width, block.height)),
                ..default()
            },
            Transform::from_xyz(block.x, block.y, OBSTACLE_Z),
            ObstacleSprite(obstacle.kind),
        ));
    }
}

// A different number every time: the current time in nanoseconds.
fn fresh_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_nanos() as u64)
        .unwrap_or(DEFAULT_SEED)
}

// The obstacles are the same on every screen; only their look changes, to
// suit the screen's background.
fn match_screen_theme(
    game: Res<Match>,
    images: Res<ObstacleSprites>,
    mut shown: Local<Option<usize>>,
    mut sprites: Query<(&ObstacleSprite, &mut Sprite)>,
) {
    let screen = game.state.current_screen;
    if *shown == Some(screen) {
        return;
    }
    *shown = Some(screen);

    let theme = SCREEN_THEMES[screen];
    for (obstacle, mut sprite) in &mut sprites {
        sprite.image = images.get(theme, obstacle.0);
    }
}
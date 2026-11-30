use bevy::prelude::*;

use crate::common::AppState;
use crate::game::{GameState, Match};
use crate::player::PlayerSide;
use crate::weapon::ShowHitboxes;

// The combat rules live in the simulation now (src/sim/combat.rs). This file
// draws attacks and blocks, and holds the debug kill keys.

pub use crate::sim::AttackType;

pub struct CombatPlugin;

impl Plugin for CombatPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            debug_kill
                .run_if(in_state(AppState::InGame))
                .run_if(in_state(GameState::Playing))
                .run_if(resource_exists::<Match>),
        )
        .add_systems(
            Update,
            draw_combat_hitboxes
                .run_if(in_state(AppState::InGame))
                .run_if(resource_exists::<Match>),
        );
    }
}

const ATTACK_COLOR: Color = Color::srgb(0.9, 0.15, 0.15);
const ATTACK_COLOR_UNARMED: Color = Color::srgb(0.95, 0.55, 0.15);
const BLOCK_COLOR: Color = Color::srgb(0.2, 0.2, 1.0);

// Outlines each fighter's active attack and block, straight from the
// simulation. Toggled with F1 along with every other hitbox — see ShowHitboxes
// in weapon.rs. The attack is orange when swung empty-handed, since the
// hitbox is smaller.
fn draw_combat_hitboxes(show: Res<ShowHitboxes>, game: Res<Match>, mut gizmos: Gizmos) {
    if !show.0 {
        return;
    }

    for fighter in &game.state.fighters {
        if fighter.is_dead() {
            continue;
        }

        if let Some(attack) = fighter.attack_hitbox() {
            let color = if fighter.attack_armed {
                ATTACK_COLOR
            } else {
                ATTACK_COLOR_UNARMED
            };
            gizmos.rect_2d(
                Vec2::new(attack.x, attack.y),
                Vec2::new(attack.width, attack.height),
                color,
            );
        }

        if let Some(block) = fighter.block_box() {
            gizmos.rect_2d(
                Vec2::new(block.x, block.y),
                Vec2::new(block.width, block.height),
                BLOCK_COLOR,
            );
        }
    }
}

// placeholder for real combat — 1 kills the left fighter, 2 kills the right
fn debug_kill(keyboard: Res<ButtonInput<KeyCode>>, mut game: ResMut<Match>) {
    if keyboard.just_pressed(KeyCode::Digit1) {
        game.state.debug_kill(PlayerSide::Left);
    }
    if keyboard.just_pressed(KeyCode::Digit2) {
        game.state.debug_kill(PlayerSide::Right);
    }
}
use bevy::prelude::*;

use crate::common::AppState;
use crate::game::{GameState, Match};
use crate::loading::despawn_with;
use crate::sim::{PlayerSide, ScrollMode};

pub struct LivesHudPlugin;

impl Plugin for LivesHudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (spawn_lives_hud, update_lives_hud)
                .chain()
                .run_if(in_state(AppState::InGame))
                .run_if(in_state(GameState::Playing))
                .run_if(resource_exists::<Match>),
        )
        .add_systems(OnExit(AppState::InGame), despawn_with::<LivesHud>);
    }
}

const HUD_MARGIN: f32 = 16.0;
const HUD_FONT_SIZE: f32 = 24.0;

/// Root of the HUD. Despawned on leaving the game (children go with it).
#[derive(Component)]
struct LivesHud;

/// One label per fighter; the text is rewritten whenever their lives change.
#[derive(Component)]
struct LivesText(PlayerSide);

fn lives_label(lives: u8) -> String {
    format!("Lives: {lives}")
}

fn spawn_lives_hud(
    mut commands: Commands,
    game: Res<Match>,
    existing: Query<(), With<LivesHud>>,
) {
    // lives only exist in autoscroll, and we only want one HUD
    if game.state.scroll_mode != ScrollMode::Autoscroll || !existing.is_empty() {
        return;
    }

    commands
        .spawn((
            LivesHud,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(HUD_MARGIN),
                left: Val::Px(HUD_MARGIN),
                right: Val::Px(HUD_MARGIN),
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            },
        ))
        .with_children(|parent| {
            for side in [PlayerSide::Left, PlayerSide::Right] {
                parent.spawn((
                    LivesText(side),
                    Text::new(lives_label(game.state.lives[side.index()])),
                    TextFont {
                        font_size: FontSize::Px(HUD_FONT_SIZE),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                ));
            }
        });
}

fn update_lives_hud(game: Res<Match>, mut labels: Query<(&LivesText, &mut Text)>) {
    for (label, mut text) in &mut labels {
        let wanted = lives_label(game.state.lives[label.0.index()]);
        if text.0 != wanted {
            text.0 = wanted;
        }
    }
}
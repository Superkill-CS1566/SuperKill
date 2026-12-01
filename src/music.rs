use bevy::prelude::*;
use bevy::audio::{PlaybackMode, Volume};
use crate::game::{GameState, Match};
use crate::sim::MatchState;
use crate::sim::SCREEN_COUNT;

use crate::{
    common::{AppState},
    loading::{LoadingAssets, despawn_with}
};

#[derive(Resource)]
pub struct BackgroundMusic {
    regular: Handle<AudioSource>,
    battle: Handle<AudioSource>,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum MusicTrack {
    Regular,
    Battle,
}

#[derive(Resource, Deref, DerefMut)]
pub struct MenuMusic(Handle<AudioSource>);

#[derive(Component)]
pub struct BGMusic;

#[derive(Component)]
pub struct MMusic;

pub struct BackgroundMusicPlugin;
impl Plugin for BackgroundMusicPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SoundState>()
            .add_systems(Startup, (load_background_music, start_menu_music))
            .add_systems(Startup, load_sound_effects)
            .add_systems(OnEnter(AppState::Loading), despawn_with::<MMusic>)
            .add_systems(OnEnter(AppState::InGame), start_background_music)
            .add_systems(OnEnter(AppState::InGame), reset_sound_effects)
            .add_systems(OnExit(AppState::InGame), despawn_with::<BGMusic>)
            .add_systems(OnExit(AppState::GameOver), start_menu_music)
            .add_systems(
                Update,
                update_sound_effects
                    .run_if(in_state(AppState::InGame))
                    .run_if(resource_exists::<Match>),
            )
            .add_systems(
                Update,
                switch_background_music
                    .run_if(in_state(AppState::InGame))
                    .run_if(resource_exists::<Match>),
            )
            .add_systems(OnEnter(AppState::GameOver), play_victory);
    }
}

fn load_background_music(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut loading_assets: ResMut<LoadingAssets>,
) {
    let regular = asset_server.load("sound/superkill_ingame_bgm.ogg");
    let battle = asset_server.load("sound/japanese_battle_theme.ogg");

    loading_assets.push(regular.clone().untyped());
    loading_assets.push(battle.clone().untyped());

    commands.insert_resource(BackgroundMusic { regular, battle });
}

fn start_background_music(
    mut commands: Commands,
    background_music: Res<BackgroundMusic>,
) {
    // Matches begin on the middle screen.
    spawn_music(&mut commands, &background_music, MusicTrack::Regular);
}

fn spawn_music(
    commands: &mut Commands,
    music: &BackgroundMusic,
    track: MusicTrack,
) {
    let sound = match track {
        MusicTrack::Regular => &music.regular,
        MusicTrack::Battle => &music.battle,
    };

    commands.spawn((
        AudioPlayer(sound.clone()),
        PlaybackSettings {
            mode: PlaybackMode::Loop,
            ..default()
        },
        BGMusic,
        track,
    ));
}

fn switch_background_music(
    mut commands: Commands,
    game: Res<Match>,
    music: Res<BackgroundMusic>,
    playing: Query<(Entity, &MusicTrack), With<BGMusic>>,
) {
    let screen = game.state.current_screen;
    let wanted = if screen == 0 || screen == SCREEN_COUNT - 1 {
        MusicTrack::Battle
    } else {
        MusicTrack::Regular
    };

    let mut already_playing = false;
    for (entity, current) in &playing {
        if *current == wanted {
            already_playing = true;
        } else {
            commands.entity(entity).despawn();
        }
    }

    if !already_playing {
        spawn_music(&mut commands, &music, wanted);
    }
}

fn start_menu_music(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands.spawn((
        AudioPlayer::new(asset_server.load("sound/superkill_menu_bgm.ogg")),
        PlaybackSettings {
            mode: bevy::audio::PlaybackMode::Loop,
            ..default()
        },
        MMusic,
    ));
}

// audio handles are kept as resource so every system can reuse
#[derive(Resource)]
struct SoundEffects {
    footsteps: [Handle<AudioSource>; 3],
    swing: Handle<AudioSource>,
    block: Handle<AudioSource>,
    hit: Handle<AudioSource>,
    jump: Handle<AudioSource>,
    land: Handle<AudioSource>,
    victory: Handle<AudioSource>,
}

// tracks what happened last frame when each fighter should make a footstep
#[derive(Resource)]
struct SoundState {
    previous: Option<MatchState>,
    step_elapsed: [f32; 2],
    next_step: [f32; 2],
    last_variant: [usize; 2],
    random_seed: u32,
}

impl Default for SoundState {
    fn default() -> Self {
        Self {
            // first frame stablishes baseline instead of playing sounds
            previous: None,
            step_elapsed: [0.0; 2],
            next_step: [0.3; 2],
            last_variant: [0; 2],
            random_seed: 0x5EED_1234,
        }
    }
}

fn load_sound_effects(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut loading_assets: ResMut<LoadingAssets>,
) {
    // load a clip and register with the game's loading screen
    let mut load = |path: &'static str| {
        let handle: Handle<AudioSource> = asset_server.load(path);
        loading_assets.push(handle.clone().untyped());
        handle
    };

    commands.insert_resource(SoundEffects {
        footsteps: [
            load("sound/footstep_stone_01.ogg"),
            load("sound/footstep_stone_02.ogg"),
            load("sound/footstep_stone_03.ogg"),
        ],
        swing: load("sound/sword_swing.ogg"),
        block: load("sound/sword_block.ogg"),
        hit: load("sound/player_hit.ogg"),
        jump: load("sound/player_jump.ogg"),
        land: load("sound/player_land.ogg"),
        victory: load("sound/player_win.ogg"),
    });
}

fn reset_sound_effects(mut state: ResMut<SoundState>) {
    // start each match with fresh footstep timers and no previous match state
    *state = SoundState::default();
}

fn play_effect(commands: &mut Commands, sound: &Handle<AudioSource>, volume: f32) {
    // each effect gets its own player, which disappears when playback finishes
    commands.spawn((
        AudioPlayer(sound.clone()),
        PlaybackSettings {
            mode: PlaybackMode::Despawn,
            volume: Volume::Linear(volume),
            ..default()
        },
    ));
}

fn random_below(state: &mut SoundState, limit: u32) -> u32 {
    // a small repeatable random generator for footstep timing and clip choice
    state.random_seed = state
        .random_seed
        .wrapping_mul(1_664_525)
        .wrapping_add(1_013_904_223);
    state.random_seed % limit
}

fn update_sound_effects(
    mut commands: Commands,
    game: Res<Match>,
    game_state: Res<State<GameState>>,
    time: Res<Time>,
    sounds: Res<SoundEffects>,
    mut state: ResMut<SoundState>,
) {
    // compare this frame with last one to play one sound when an action starts
    if let Some(previous) = &state.previous {
        for i in 0..2 {
            let old = &previous.fighters[i];
            let fighter = &game.state.fighters[i];
            let old_defender = &previous.fighters[1 - i];
            let defender = &game.state.fighters[1 - i];

            // fighter began an attack
            if old.attack.is_none() && fighter.attack.is_some() {
                play_effect(&mut commands, &sounds.swing, 0.6);
            }

            // if attack connected, the defender was blocking
            if !old.attack_has_hit
                && fighter.attack_has_hit
                && defender.blocking
                && defender.health == old_defender.health
                && fighter
                    .attack_hitbox()
                    .is_some_and(|hitbox| hitbox.overlaps(&defender.body()))
            {
                play_effect(&mut commands, &sounds.block, 0.7);
            }

            // damage or a new death means fighter was hit
            if fighter.health < old.health
                || (old.death.is_none() && fighter.death.is_some())
            {
                play_effect(&mut commands, &sounds.hit, 0.75);
            }

            // ground contact changes distinguish jumping from landing
            if old.grounded && !fighter.grounded && fighter.vy > 0.0 {
                play_effect(&mut commands, &sounds.jump, 0.65);
            } else if !old.grounded && fighter.grounded && old.vy < 0.0 {
                play_effect(&mut commands, &sounds.land, 0.6);
            }
        }

        // detect a thrown sword that just changed from flying to impacted
        for sword in &game.state.swords {
            let just_impacted = previous
                .swords
                .iter()
                .find(|old| old.id == sword.id)
                .is_some_and(|old| {
                    old.impact_ticks.is_none() && sword.impact_ticks.is_some()
                });

            if !just_impacted {
                continue;
            }

            // play a block sound only if sword met a facing defender's block
            let defender = &game.state.fighters[sword.owner.other().index()];
            if defender.blocking
                && sword.direction * defender.facing < 0.0
                && sword.hitbox().overlaps(&defender.body())
            {
                play_effect(&mut commands, &sounds.block, 0.7);
            }
        }
    }

    // save the current match so the next frame can detect changes
    state.previous = Some(game.state.clone());

    for i in 0..2 {

        let fighter = &game.state.fighters[i];

        // footsteps only play while an alive fighter moves on the ground
        let walking = *game_state.get() == GameState::Playing
            && game.state.winner.is_none()
            && fighter.death.is_none()
            && fighter.grounded
            && fighter.vx.abs() > 1.0;

        if !walking {

            // restart interval when fighter stops walking
            state.step_elapsed[i] = 0.0;
            continue;
        }

        state.step_elapsed[i] += time.delta_secs();
        if state.step_elapsed[i] >= state.next_step[i] {
            state.step_elapsed[i] = 0.0;

            // schedule next step 250-350ms later
            state.next_step[i] = 0.25 + random_below(&mut state, 101) as f32 / 1000.0;

            let advance = 1 + random_below(&mut state, 2) as usize;
            // pick either of the two clips, avoiding repeat
            state.last_variant[i] = (state.last_variant[i] + advance) % 3;
            play_effect(
                &mut commands,
                &sounds.footsteps[state.last_variant[i]],
                0.45,
            );
        }
    }
}

fn play_victory(mut commands: Commands, sounds: Res<SoundEffects>) {

    // plays victory sound when game enters gameover state
    play_effect(&mut commands, &sounds.victory, 0.8);
}
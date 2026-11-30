use bevy::prelude::*;

use crate::{
    common::{AppState},
    loading::{LoadingAssets, despawn_with}
};

#[derive(Resource, Deref, DerefMut)]
pub struct BackgroundMusic(Handle<AudioSource>);

#[derive(Resource, Deref, DerefMut)]
pub struct MenuMusic(Handle<AudioSource>);

#[derive(Component)]
pub struct BGMusic;

#[derive(Component)]
pub struct MMusic;

pub struct BackgroundMusicPlugin;
impl Plugin for BackgroundMusicPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, (load_background_music, start_menu_music))
            .add_systems(OnEnter(AppState::Loading), despawn_with::<MMusic>)
            .add_systems(OnEnter(AppState::MainMenu), start_menu_music)
            .add_systems(OnEnter(AppState::InGame), start_background_music)
            .add_systems(OnExit(AppState::InGame), despawn_with::<BGMusic>);
    }
}

fn load_background_music(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut loading_assets: ResMut<LoadingAssets>,
) {
    let bg_music_handle = asset_server.load("sound/superkill_ingame_bgm.ogg");
    loading_assets.push(bg_music_handle.clone().untyped());
    commands.insert_resource(BackgroundMusic(bg_music_handle));
}

fn start_background_music(mut commands: Commands, background_music: Res<BackgroundMusic>) {
    commands.spawn((
        AudioPlayer(background_music.clone()),
        PlaybackSettings {
            mode: bevy::audio::PlaybackMode::Loop,
            ..default()
        },
        BGMusic,
    ));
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
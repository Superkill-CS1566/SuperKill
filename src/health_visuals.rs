use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::sprite::Anchor;
use bevy::transform::TransformSystems;

use crate::common::AppState;
use crate::game::{GameState, Match};
use crate::loading::despawn_with;
use crate::player::{FighterView, PlayerSide};
use crate::sim::fighter::MAX_HEALTH;

pub struct HealthVisualsPlugin;

impl Plugin for HealthVisualsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OutlineSheets>()
            .add_systems(Startup, make_priority_arrow)
            .add_systems(OnEnter(AppState::InGame), spawn_priority_arrow)
            .add_systems(
                PostUpdate,
                (
                    spawn_health_bars,
                    update_health_bars,
                    tint_low_health,
                    update_outlines,
                    update_priority_arrow,
                )
                    .chain()
                    .run_if(in_state(AppState::InGame))
                    .run_if(in_state(GameState::Playing))
                    .run_if(resource_exists::<Match>)
                    .before(TransformSystems::Propagate),
            )
            .add_systems(
                OnExit(AppState::InGame),
                (despawn_with::<HealthBar>, despawn_with::<PriorityArrow>),
            );

        #[cfg(debug_assertions)]
        app.add_systems(
            Update,
            preview_low_health
                .run_if(in_state(AppState::InGame))
                .run_if(in_state(GameState::Playing))
                .run_if(resource_exists::<Match>),
        );
    }
}

const BAR_WIDTH: f32 = 54.0;
const BAR_HEIGHT: f32 = 5.0;
const BAR_OFFSET: f32 = 32.0;
const HEALTHY_COLOR: Color = Color::srgb(0.2, 0.85, 0.5);
const LOW_COLOR: Color = Color::srgb(1.0, 0.22, 0.18);

/// Each player's outline color.
fn outline_color(side: PlayerSide) -> Color {
    match side {
        PlayerSide::Left => Color::srgb(0.25, 0.55, 1.0), // blue
        PlayerSide::Right => Color::srgb(1.0, 0.3, 0.25), // red
    }
}

#[derive(Component)]
struct HealthBar {
    owner: Entity,
    fill: bool,
}

/// The sprite that draws a fighter's outline, as a child just behind them.
#[derive(Component)]
struct Outline;

/// The outline version of each sprite sheet, made the first time it's shown.
#[derive(Resource, Default)]
struct OutlineSheets(HashMap<AssetId<Image>, Handle<Image>>);

fn health_ratio(health: u8, max_health: u8) -> f32 {
    if max_health == 0 {
        return 0.0;
    }
    f32::from(health.min(max_health)) / f32::from(max_health)
}

fn is_low_health(health: u8, max_health: u8) -> bool {
    health > 0 && health < max_health && u16::from(health) * 2 <= u16::from(max_health)
}

fn warning_color(seconds: f32) -> Color {
    let pulse = (seconds * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    Color::srgb(1.0, 0.55 + 0.2 * pulse, 0.55 + 0.2 * pulse)
}

fn spawn_health_bars(mut commands: Commands, players: Query<(Entity, &FighterView), Added<FighterView>>) {
    for (owner, view) in &players {
        for fill in [false, true] {
            commands.spawn((
                Sprite::from_color(
                    if fill {
                        HEALTHY_COLOR
                    } else {
                        Color::srgb(0.08, 0.08, 0.1)
                    },
                    if fill {
                        Vec2::new(BAR_WIDTH, BAR_HEIGHT)
                    } else {
                        Vec2::new(BAR_WIDTH + 4.0, BAR_HEIGHT + 4.0)
                    },
                ),
                Transform::default(),
                HealthBar { owner, fill },
            ));
        }

        // the outline: a child, so it moves with the fighter, drawn just behind
        // them and tinted their color. Hidden until update_outlines fills it in.
        let outline = commands
            .spawn((
                Sprite {
                    color: outline_color(view.0),
                    ..default()
                },
                Anchor::CENTER,
                Transform::from_xyz(0.0, 0.0, -0.1),
                Visibility::Hidden,
                Outline,
            ))
            .id();
        commands.entity(owner).add_child(outline);
    }
}

fn update_health_bars(
    mut commands: Commands,
    game: Res<Match>,
    owners: Query<(&FighterView, &Transform)>,
    mut bars: Query<
        (
            Entity,
            &HealthBar,
            &mut Sprite,
            &mut Transform,
            &mut Visibility,
        ),
        Without<FighterView>,
    >,
) {
    for (entity, bar, mut sprite, mut transform, mut visibility) in &mut bars {
        let Ok((view, owner_transform)) = owners.get(bar.owner) else {
            commands.entity(entity).despawn();
            continue;
        };
        let fighter = game.state.fighter(view.0);

        *visibility = if fighter.is_dead() || fighter.health == 0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        let mut position = owner_transform.translation;
        position.y += fighter.height() / 2.0 + BAR_OFFSET;
        position.z += if bar.fill { 3.0 } else { 2.0 };
        if bar.fill {
            let width = BAR_WIDTH * health_ratio(fighter.health, MAX_HEALTH);
            sprite.custom_size = Some(Vec2::new(width, BAR_HEIGHT));
            sprite.color = if is_low_health(fighter.health, MAX_HEALTH) {
                LOW_COLOR
            } else {
                HEALTHY_COLOR
            };
            position.x -= (BAR_WIDTH - width) / 2.0;
        }
        transform.translation = position;
    }
}

fn tint_low_health(
    time: Res<Time>,
    game: Res<Match>,
    mut players: Query<(&FighterView, &mut Sprite)>,
) {
    for (view, mut sprite) in &mut players {
        let fighter = game.state.fighter(view.0);
        sprite.color = if !fighter.is_dead() && is_low_health(fighter.health, MAX_HEALTH) {
            warning_color(time.elapsed_secs())
        } else {
            Color::WHITE
        };
    }
}

// Every frame, each outline shows exactly what its fighter shows — same frame,
// facing, and crouch offset — but from the outline version of the sheet.
fn update_outlines(
    mut images: ResMut<Assets<Image>>,
    mut sheets: ResMut<OutlineSheets>,
    fighters: Query<(&Sprite, &Anchor, &Children), (With<FighterView>, Without<Outline>)>,
    mut outlines: Query<(&mut Sprite, &mut Anchor, &mut Visibility), With<Outline>>,
) {
    for (sprite, anchor, children) in &fighters {
        // the drawn size is the frame size, one world unit per pixel
        let frame = sprite.custom_size.unwrap_or(Vec2::splat(100.0)).as_uvec2();
        let Some(sheet) = outline_sheet(&mut images, &mut sheets, &sprite.image, frame) else {
            continue; // the sheet is still loading
        };
        for child in children.iter() {
            let Ok((mut outline, mut outline_anchor, mut visibility)) = outlines.get_mut(child) else {
                continue;
            };
            outline.image = sheet.clone();
            outline.texture_atlas = sprite.texture_atlas.clone();
            outline.custom_size = sprite.custom_size;
            outline.flip_x = sprite.flip_x;
            *outline_anchor = anchor.clone();
            *visibility = Visibility::Inherited;
        }
    }
}

// The outline version of a sheet: white on every clear pixel that touches the
// drawing, clear everywhere else. The white gets tinted by the sprite's color.
fn outline_sheet(
    images: &mut Assets<Image>,
    sheets: &mut OutlineSheets,
    original: &Handle<Image>,
    frame: UVec2,
) -> Option<Handle<Image>> {
    if let Some(sheet) = sheets.0.get(&original.id()) {
        return Some(sheet.clone());
    }
    let source = images.get(original)?;
    let (w, h) = (source.width(), source.height());
    let (fw, fh) = (frame.x.max(1), frame.y.max(1));

    // which pixels are part of the drawing, read once
    let drawn: Vec<bool> = (0..w * h)
        .map(|i| source.get_color_at(i % w, i / w).is_ok_and(|c| c.alpha() > 0.5))
        .collect();
    let is_drawn = |x: u32, y: u32| drawn[(y * w + x) as usize];

    let mut outline = source.clone();
    for y in 0..h {
        for x in 0..w {
            // the four neighbours, skipping any off the image or in another
            // frame, so no frame's outline leaks into the next
            let neighbours = [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)];
            let touches = neighbours.iter().any(|&(nx, ny)| {
                nx < w && ny < h && nx / fw == x / fw && ny / fh == y / fh && is_drawn(nx, ny)
            });
            let color = if !is_drawn(x, y) && touches { Color::WHITE } else { Color::NONE };
            let _ = outline.set_color_at(x, y, color);
        }
    }

    let handle = images.add(outline);
    sheets.0.insert(original.id(), handle.clone());
    Some(handle)
}

// ---------------------------------------------------------------- priority arrow

/// How big the arrow is drawn on screen, in pixels: its 16x12 image at 3x.
const ARROW_SIZE: Vec2 = Vec2::new(80.0, 60.0);
/// Distance from the top and side of the window.
const ARROW_MARGIN: f32 = 16.0;
/// One full fade out and back in, in seconds.
const ARROW_PULSE_SECONDS: f32 = 1.2;
/// How faint the arrow gets at the bottom of the fade.
const ARROW_MIN_ALPHA: f32 = 0.3;

/// The on-screen arrow showing who has priority.
#[derive(Component)]
struct PriorityArrow;

/// The arrow's image, made once at startup.
#[derive(Resource)]
struct PriorityArrowImage(Handle<Image>);

// A small pixel arrow pointing right: white, so the player's color tints it,
// with a dark edge so it shows up on any background.
fn make_priority_arrow(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let (w, h) = (16u32, 12u32);
    let mut image = Image::new_fill(
        Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );

    // inside: a shaft on the left and a triangle head on the right, both
    // centered on the middle row, with one pixel left all round for the edge
    let middle = (h as f32 - 1.0) / 2.0;
    let inside = |x: i32, y: i32| -> bool {
        if x < 1 || y < 1 || x > w as i32 - 2 || y > h as i32 - 2 {
            return false;
        }
        let from_middle = (y as f32 - middle).abs();
        let shaft = x <= 9 && from_middle <= 1.5;
        let head = x >= 9 && from_middle <= (14 - x) as f32 + 0.5;
        shaft || head
    };

    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                .iter()
                .any(|&(dx, dy)| inside(x + dx, y + dy));
            let color = if inside(x, y) {
                Color::WHITE
            } else if edge {
                Color::srgb(0.05, 0.05, 0.07)
            } else {
                Color::NONE
            };
            let _ = image.set_color_at(x as u32, y as u32, color);
        }
    }

    commands.insert_resource(PriorityArrowImage(images.add(image)));
}

fn spawn_priority_arrow(mut commands: Commands, arrow: Res<PriorityArrowImage>) {
    commands.spawn((
        ImageNode::new(arrow.0.clone()),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(ARROW_MARGIN),
            width: Val::Px(ARROW_SIZE.x),
            height: Val::Px(ARROW_SIZE.y),
            ..default()
        },
        Visibility::Hidden,
        PriorityArrow,
    ));
}

// How visible the arrow is, `seconds` after priority last changed hands.
// Cosine starts at its peak, so a new arrow appears fully visible, then fades
// to ARROW_MIN_ALPHA and back once per ARROW_PULSE_SECONDS.
fn arrow_alpha(seconds: f32) -> f32 {
    let wave = (seconds / ARROW_PULSE_SECONDS * std::f32::consts::TAU).cos() * 0.5 + 0.5;
    ARROW_MIN_ALPHA + (1.0 - ARROW_MIN_ALPHA) * wave
}

// The left player runs right, so their arrow sits top right, pointing right;
// the right player's sits top left, pointing left. No priority, no arrow.
fn update_priority_arrow(
    time: Res<Time>,
    game: Res<Match>,
    // who had priority last frame, and when they got it, so the pulse
    // restarts from fully visible each time priority changes hands
    mut last: Local<(Option<PlayerSide>, f32)>,
    mut arrows: Query<(&mut ImageNode, &mut Node, &mut Visibility), With<PriorityArrow>>,
) {
    let now = time.elapsed_secs();
    if game.state.priority != last.0 {
        *last = (game.state.priority, now);
    }
    let alpha = arrow_alpha(now - last.1);

    for (mut image, mut node, mut visibility) in &mut arrows {
        let Some(holder) = game.state.priority else {
            *visibility = Visibility::Hidden;
            continue;
        };
        *visibility = Visibility::Inherited;
        image.color = outline_color(holder).with_alpha(alpha);
        match holder {
            PlayerSide::Left => {
                node.left = Val::Auto;
                node.right = Val::Px(ARROW_MARGIN);
                image.flip_x = false;
            }
            PlayerSide::Right => {
                node.left = Val::Px(ARROW_MARGIN);
                node.right = Val::Auto;
                image.flip_x = true;
            }
        }
    }
}

// Debug: 3 and 4 flip each fighter between full and low health.
#[cfg(debug_assertions)]
fn preview_low_health(keyboard: Res<ButtonInput<KeyCode>>, mut game: ResMut<Match>) {
    for side in [PlayerSide::Left, PlayerSide::Right] {
        let key = match side {
            PlayerSide::Left => KeyCode::Digit3,
            PlayerSide::Right => KeyCode::Digit4,
        };
        if !keyboard.just_pressed(key) {
            continue;
        }

        let fighter = &mut game.state.fighters[side.index()];
        if fighter.is_dead() {
            continue;
        }
        fighter.health = if is_low_health(fighter.health, MAX_HEALTH) {
            MAX_HEALTH
        } else {
            MAX_HEALTH / 2
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{Death, FighterState, PlayerSide, Terrain};

    fn left_fighter(app: &mut App) -> &mut FighterState {
        &mut app.world_mut().resource_mut::<Match>().into_inner().state.fighters[0]
    }

    #[test]
    fn low_health_threshold_and_ratio_handle_edge_cases() {
        assert!(is_low_health(1, 2));
        assert!(is_low_health(2, 5));
        assert!(!is_low_health(2, 2));
        assert!(!is_low_health(0, 2));
        assert!(!is_low_health(1, 1));
        assert!(!is_low_health(0, 0));
        assert!(!is_low_health(200, 255));
        assert_eq!(health_ratio(1, 2), 0.5);
        assert_eq!(health_ratio(4, 2), 1.0);
        assert_eq!(health_ratio(1, 0), 0.0);
    }

    #[test]
    fn bars_and_tint_update_after_damage_death_and_respawn() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(Match::new(Terrain::flat(), crate::sim::ScrollMode::Free))
            .add_systems(
                PostUpdate,
                (spawn_health_bars, update_health_bars, tint_low_health).chain(),
            );
        let owner = app
            .world_mut()
            .spawn((
                FighterView(PlayerSide::Left),
                Sprite::default(),
                Transform::default(),
            ))
            .id();
        app.update();
        assert_eq!(
            app.world_mut()
                .query::<&HealthBar>()
                .iter(app.world())
                .count(),
            2
        );

        left_fighter(&mut app).health = 1;
        app.update();
        assert_ne!(
            app.world().get::<Sprite>(owner).unwrap().color,
            Color::WHITE
        );
        let world = app.world_mut();
        for (bar, sprite, transform) in world
            .query::<(&HealthBar, &Sprite, &Transform)>()
            .iter(world)
        {
            if bar.fill {
                assert_eq!(sprite.custom_size.unwrap().x, BAR_WIDTH / 2.0);
                assert_eq!(sprite.color, LOW_COLOR);
                assert_eq!(transform.translation.x, -BAR_WIDTH / 4.0);
            }
        }

        left_fighter(&mut app).death = Some(Death {
            killer_x: 0.0,
            ticks_down: 0,
        });
        app.update();
        let world = app.world_mut();
        for visibility in world
            .query_filtered::<&Visibility, With<HealthBar>>()
            .iter(world)
        {
            assert_eq!(*visibility, Visibility::Hidden);
        }

        let fighter = left_fighter(&mut app);
        fighter.death = None;
        fighter.health = MAX_HEALTH;
        app.update();
        assert_eq!(
            app.world().get::<Sprite>(owner).unwrap().color,
            Color::WHITE
        );
        let world = app.world_mut();
        for (bar, sprite, visibility) in world
            .query::<(&HealthBar, &Sprite, &Visibility)>()
            .iter(world)
        {
            assert_eq!(*visibility, Visibility::Inherited);
            if bar.fill {
                assert_eq!(sprite.custom_size.unwrap().x, BAR_WIDTH);
                assert_eq!(sprite.color, HEALTHY_COLOR);
            }
        }
        app.world_mut().entity_mut(owner).despawn();
        app.update();
        assert_eq!(
            app.world_mut()
                .query::<&HealthBar>()
                .iter(app.world())
                .count(),
            0
        );
    }
}
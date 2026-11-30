use bevy::prelude::*;

use crate::common::AppState;
use crate::game::{GameState, Match};
use crate::loading::LoadingAssets;
use crate::player::FighterView;
use crate::sim::fighter::{DROP_LANDING_LAG_TICKS, THROW_FRAME_SECONDS};
use crate::sim::AttackType;

pub struct AnimationPlugin;

impl Plugin for AnimationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, load_player_sheets).add_systems(
            Update,
            (pick_anim_state, advance_anim)
                .chain()
                .run_if(in_state(AppState::InGame))
                .run_if(in_state(GameState::Playing))
                .run_if(resource_exists::<Match>),
        );
    }
}

// ---------------------------------------------------------------- assets

pub struct Sheet {
    image: Handle<Image>,
    layout: Handle<TextureAtlasLayout>,
    /// How big one frame is drawn: its cell size, one world unit per pixel.
    size: Vec2,
}

#[derive(Resource)]
pub struct PlayerSheets {
    idle: Sheet,
    run: Sheet,
    crouch: Sheet,
    jump: Sheet,
    throw: Sheet,
    drop_attack: Sheet,
    standing_attack: Sheet,
    crouching_attack: Sheet,
    block: Sheet,
    crouch_block: Sheet,
}

/// Cell size of most player sheets. Must divide each PNG's width exactly or
/// frames drift sideways during playback.
const PLAYER_CELL_W: u32 = 100;
const PLAYER_CELL_H: u32 = 100;
/// The standing stab reaches further than 100 pixels allow, so its frames are
/// wider, with the character centered in each so the body stays put.
const STANDING_ATTACK_CELL_W: u32 = 200;

/// How large the character is drawn, in world units. Keep the same ratio as
/// the cell above. The collision box doesn't change with this.
pub const PLAYER_SPRITE_W: f32 = 100.0;
pub const PLAYER_SPRITE_H: f32 = 100.0;

fn load_player_sheets(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
    mut loading_assets: ResMut<LoadingAssets>,
) {
    let mut sheet = |path: &str, frames: u32, width: u32| -> Sheet {
        let image: Handle<Image> = asset_server.load(path.to_string());
        loading_assets.0.push(image.clone().untyped());
        let layout = layouts.add(TextureAtlasLayout::from_grid(
            UVec2::new(width, PLAYER_CELL_H),
            frames,
            1,
            None,
            None,
        ));
        let size = Vec2::new(width as f32, PLAYER_CELL_H as f32);
        Sheet { image, layout, size }
    };

    commands.insert_resource(PlayerSheets {
        idle: sheet("sprites/player/player_standing.png", 4, PLAYER_CELL_W),
        run: sheet("sprites/player/player_running.png", 8, PLAYER_CELL_W),
        crouch: sheet("sprites/player/player_crouching.png", 4, PLAYER_CELL_W),
        jump: sheet("sprites/player/player_jumping.png", 6, PLAYER_CELL_W),
        throw: sheet("sprites/player/player_throwing.png", 6, PLAYER_CELL_W),
        drop_attack: sheet("sprites/player/jumping_attack.png", 6, PLAYER_CELL_W),
        standing_attack: sheet("sprites/player/standing_attack.png", 6, STANDING_ATTACK_CELL_W),
        crouching_attack: sheet("sprites/player/crouching_attack.png", 6, PLAYER_CELL_W),
        block: sheet("sprites/player/standing_block.png", 4, PLAYER_CELL_W),
        crouch_block: sheet("sprites/player/crouching_block.png", 4, PLAYER_CELL_W),
    });
}

// ---------------------------------------------------------------- states

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnimState {
    Idle,
    Run,
    Crouch,
    /// The crouch frames played backward on release.
    CrouchExit,
    /// Launch frames, holding the last one while airborne.
    Jump,
    /// The two landing frames at the end of the jump sheet.
    Land,
    Throw,
    /// Standing swing, standing_attack sheet.
    StandingAttack,
    /// Crouching swing, crouching_attack sheet.
    CrouchAttack,
    /// Drop attack, in the air: the first three frames of the drop sheet,
    /// holding the last one until the fighter lands.
    DropAttack,
    /// Landing from a drop: the last three frames of the drop sheet, spread
    /// over the landing stun so they end exactly when it does.
    DropLand,
    /// Raising the guard while standing, then holding it.
    Block,
    /// The same, while crouching.
    CrouchBlock,
}

enum LoopMode {
    /// Cycles forever.
    Repeat,
    /// Plays to the last frame and stays there.
    HoldLast,
    /// Plays through once, then hands control back.
    Once,
    /// Plays from last frame to first, then hands control back.
    OnceReverse,
}

impl AnimState {
    /// Inclusive frame range within this state's sheet.
    fn range(self) -> (usize, usize) {
        match self {
            AnimState::Idle => (0, 3),
            AnimState::Run => (0, 7),
            AnimState::Crouch | AnimState::CrouchExit => (0, 3),
            AnimState::Jump => (0, 3),
            AnimState::Land => (4, 5),
            AnimState::Throw => (0, 5),
            AnimState::StandingAttack | AnimState::CrouchAttack => (0, 5),
            AnimState::DropAttack => (0, 2),
            AnimState::DropLand => (3, 5),
            AnimState::Block | AnimState::CrouchBlock => (0, 3),
        }
    }

    fn frame_time(self) -> f32 {
        match self {
            AnimState::Idle => 0.16,
            AnimState::Run => 0.08,
            AnimState::Crouch => 0.16,
            AnimState::CrouchExit => 0.04,
            AnimState::Jump => 0.07,
            AnimState::Land => 0.07,
            // must match the simulation's throw, or the sword leaves on the wrong frame
            AnimState::Throw => THROW_FRAME_SECONDS,
            AnimState::DropAttack => 0.05,
            // not used: these follow the fighter's own timers, in advance_anim
            AnimState::StandingAttack | AnimState::CrouchAttack | AnimState::DropLand => 0.05,
            // the guard is up within about 0.2 s of a 0.6 s block
            AnimState::Block | AnimState::CrouchBlock => 0.05,
        }
    }

    fn loop_mode(self) -> LoopMode {
        match self {
            AnimState::Idle | AnimState::Run | AnimState::Crouch => LoopMode::Repeat,
            // a block raises the guard, then holds it until the block ends
            AnimState::Jump | AnimState::Block | AnimState::CrouchBlock => LoopMode::HoldLast,
            AnimState::CrouchExit => LoopMode::OnceReverse,
            AnimState::Land | AnimState::Throw => LoopMode::Once,
            AnimState::StandingAttack | AnimState::CrouchAttack => LoopMode::Once,
            // the swing comes down, then holds until the fighter lands
            AnimState::DropAttack | AnimState::DropLand => LoopMode::HoldLast,
        }
    }

    /// One-shots keep control until they finish.
    fn locks(self) -> bool {
        matches!(
            self,
            AnimState::CrouchExit | AnimState::Land | AnimState::Throw
        )
    }

    fn sheet(self, sheets: &PlayerSheets) -> &Sheet {
        match self {
            AnimState::Idle => &sheets.idle,
            AnimState::Run => &sheets.run,
            AnimState::Crouch | AnimState::CrouchExit => &sheets.crouch,
            AnimState::Jump | AnimState::Land => &sheets.jump,
            AnimState::Throw => &sheets.throw,
            AnimState::StandingAttack => &sheets.standing_attack,
            AnimState::CrouchAttack => &sheets.crouching_attack,
            AnimState::DropAttack | AnimState::DropLand => &sheets.drop_attack,
            AnimState::Block => &sheets.block,
            AnimState::CrouchBlock => &sheets.crouch_block,
        }
    }

    fn is_block(self) -> bool {
        matches!(self, AnimState::Block | AnimState::CrouchBlock)
    }
}

#[derive(Component)]
pub struct PlayerAnim {
    state: AnimState,
    frame: usize,
    timer: Timer,
    finished: bool,
    /// Movement animation to pick back up after a one-shot, so a throw
    /// doesn't restart the run cycle from frame 0.
    resume: Option<(AnimState, usize)>,
}

impl PlayerAnim {
    pub fn new() -> Self {
        Self {
            state: AnimState::Idle,
            frame: 0,
            timer: Timer::from_seconds(AnimState::Idle.frame_time(), TimerMode::Repeating),
            finished: false,
            resume: None,
        }
    }

    pub fn starting_sheet(sheets: &PlayerSheets) -> (Handle<Image>, TextureAtlas) {
        let sheet = AnimState::Idle.sheet(sheets);
        (
            sheet.image.clone(),
            TextureAtlas {
                layout: sheet.layout.clone(),
                index: 0,
            },
        )
    }
}

// ---------------------------------------------------------------- systems

// Decides which animation should be playing, and swaps sheets on a change.
fn pick_anim_state(
    sheets: Res<PlayerSheets>,
    game: Res<Match>,
    mut players: Query<(&FighterView, &mut PlayerAnim, &mut Sprite)>,
) {
    for (view, mut anim, mut sprite) in &mut players {
        let fighter = game.state.fighter(view.0);
        let previous = anim.state;

        // a one-shot holds the screen until it ends — except that leaving the
        // ground cancels a landing
        if previous.locks() && !anim.finished {
            let jump_cancels_land = previous == AnimState::Land && !fighter.grounded;
            if !jump_cancels_land {
                continue;
            }
        }

        // Landing lag only ever comes from a drop, so it means "landing from a
        // drop." Checked first: on the tick a drop lands, the attack itself
        // hasn't ended yet.
        let next = if fighter.landing_lag > 0 {
            AnimState::DropLand
        } else if let Some(attack) = fighter.attack {
            match attack {
                AttackType::Standing => AnimState::StandingAttack,
                AttackType::Crouching => AnimState::CrouchAttack,
                AttackType::Jumping => AnimState::DropAttack,
            }
        } else if fighter.throw_ticks.is_some() {
            AnimState::Throw
        } else if fighter.blocking {
            // checked before jumping and crouching, so a block shows in the
            // air too, and crouching picks the crouched version
            if fighter.crouching {
                AnimState::CrouchBlock
            } else {
                AnimState::Block
            }
        } else if !fighter.grounded {
            AnimState::Jump
        } else if fighter.crouching {
            AnimState::Crouch
        } else if previous == AnimState::Jump {
            AnimState::Land
        } else if matches!(previous, AnimState::Crouch | AnimState::CrouchBlock) {
            AnimState::CrouchExit
        } else if fighter.vx != 0.0 {
            AnimState::Run
        } else {
            AnimState::Idle
        };

        if next == previous {
            continue;
        }

        // remember where the movement cycle was, so the throw can resume it
        if next == AnimState::Throw && matches!(previous, AnimState::Idle | AnimState::Run) {
            anim.resume = Some((previous, anim.frame));
        }

        let resumed = match anim.resume {
            Some((state, frame)) if state == next => Some(frame),
            _ => None,
        };
        if resumed.is_some() {
            anim.resume = None;
        }

        // crouching or standing up mid-block: the guard is already raised,
        // so go straight to the held frame instead of raising it again
        let guard_already_up = previous.is_block() && next.is_block();

        let (first, last) = next.range();
        anim.frame = match resumed {
            Some(frame) => frame,
            None if guard_already_up => last,
            None => match next.loop_mode() {
                LoopMode::OnceReverse => last,
                _ => first,
            },
        };
        anim.state = next;
        anim.finished = false;
        anim.timer = Timer::from_seconds(next.frame_time(), TimerMode::Repeating);

        let sheet = next.sheet(&sheets);
        sprite.image = sheet.image.clone();
        // wider sheets are drawn wider, so their pixels stay the same size
        sprite.custom_size = Some(sheet.size);
        sprite.texture_atlas = Some(TextureAtlas {
            layout: sheet.layout.clone(),
            index: anim.frame,
        });
    }
}

// Steps the current animation and writes the atlas index.
fn advance_anim(
    time: Res<Time>,
    game: Res<Match>,
    mut players: Query<(&FighterView, &mut PlayerAnim, &mut Sprite)>,
) {
    for (view, mut anim, mut sprite) in &mut players {
        let fighter = game.state.fighter(view.0);
        // sheets are drawn facing right
        sprite.flip_x = fighter.facing < 0.0;

        // Some animations are timed by the fighter's own countdowns instead of
        // a clock, so they always line up with the simulation exactly — online
        // too. Each pairs what's left of the countdown with its full length.
        let countdown = match anim.state {
            // the swings fill the time their hitbox is out
            AnimState::StandingAttack => {
                Some((fighter.attack_ticks, AttackType::Standing.spec().active_ticks))
            }
            AnimState::CrouchAttack => {
                Some((fighter.attack_ticks, AttackType::Crouching.spec().active_ticks))
            }
            // the landing frames fill the landing stun
            AnimState::DropLand => Some((fighter.landing_lag, DROP_LANDING_LAG_TICKS)),
            _ => None,
        };
        if let Some((left, total)) = countdown {
            anim.frame = frame_for(anim.state, left, total);
            if let Some(atlas) = &mut sprite.texture_atlas {
                atlas.index = anim.frame;
            }
            continue;
        }

        if anim.finished {
            continue;
        }

        anim.timer.tick(time.delta());
        if !anim.timer.just_finished() {
            continue;
        }

        let (first, last) = anim.state.range();
        match anim.state.loop_mode() {
            LoopMode::Repeat => {
                anim.frame = if anim.frame >= last { first } else { anim.frame + 1 };
            }
            LoopMode::HoldLast | LoopMode::Once => {
                if anim.frame >= last {
                    anim.finished = true;
                } else {
                    anim.frame += 1;
                }
            }
            LoopMode::OnceReverse => {
                if anim.frame <= first {
                    anim.finished = true;
                } else {
                    anim.frame -= 1;
                }
            }
        }

        if let Some(atlas) = &mut sprite.texture_atlas {
            atlas.index = anim.frame;
        }
    }
}

// Which frame of `state` to show, given how many ticks of a countdown are left
// out of its full length. The countdown is split evenly between the frames:
// an 11-tick standing swing over 6 frames shows each for about 2 ticks.
fn frame_for(state: AnimState, left: u16, total: u16) -> usize {
    let (first, last) = state.range();
    let frames = last - first + 1;
    let total = (total as usize).max(1);
    let elapsed = total.saturating_sub(left as usize);
    first + (elapsed * frames / total).min(frames - 1)
}
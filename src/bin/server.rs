//! The game server. It runs the one copy of the match that counts.
//!
//! Each client sends only its inputs. The server steps the simulation at the
//! fixed tick rate — the same code local play runs — and sends every client the
//! resulting state. There's no Bevy here: the rules come straight from the
//! library's simulation.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use postcard::{from_bytes, to_allocvec};
use tokio::net::UdpSocket;
use tokio::time::interval;

use superkill::protocol::{ClientMessage, ServerMessage, ONLINE_LEVEL, SERVER_PORT};
use superkill::sim::obstacles::with_obstacles;
use superkill::sim::{FighterState, Input, MatchState, ScrollMode, PlayerSide, Terrain, DEFAULT_SEED, TICK_SECONDS};

/// A client silent this long has their fighter stand still, so a stalled
/// connection doesn't leave them running in one direction.
const INPUT_TIMEOUT: Duration = Duration::from_millis(250);
/// A client silent this long has left, and their slot opens up.
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the final state stays up after a win before a new match starts.
const RESTART_DELAY_TICKS: u32 = 180;
/// Limit combat rewind to nine server ticks, or 150 ms at 60 Hz.
const MAX_REWIND_TICKS: u32 = 9;
/// Keep enough states to replay nine ticks and still look nine ticks further back.
const HISTORY_TICKS: usize = (MAX_REWIND_TICKS as usize) * 2 + 2;

/// Store only the state needed to check past melee targets.
#[derive(Clone)]
struct HistoryFrame {
    server_tick: u32,
    screen: usize,
    fighters: [FighterState; 2],
}

// Keep inputs and the full state before each recent tick for bounded replay.
struct StepRecord {
    server_tick: u32,
    before: MatchState,
    inputs: [Input; 2],
    attack_seen: [Option<u32>; 2],
    throw_seen: [Option<u32>; 2],
}

struct Client {
    side: PlayerSide,
    last_heard: Instant,
    /// Number of the newest input already used, so repeats and late packets
    /// are ignored.
    last_seq: Option<u32>,
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", SERVER_PORT)).await?;
    println!("Server listening on port {SERVER_PORT}");

    // the ground plus its obstacles, placed exactly as each client places them
    let terrain = with_obstacles(ONLINE_LEVEL, Terrain::generate(ONLINE_LEVEL, DEFAULT_SEED), DEFAULT_SEED);
    let mut game = MatchState::new(ScrollMode::Free);
    // each fighter's input for the next tick, built up from their packets
    let mut pending = [Input::default(); 2];
    let mut clients: HashMap<SocketAddr, Client> = HashMap::new();
    let mut server_tick: u32 = 0;
    let mut ticks_since_win: u32 = 0;
    // each player's newest input that has gone into a step — recorded when a
    // step uses the inputs, not when they arrive, since the match doesn't run
    // while waiting for a second player
    let mut last_applied: [Option<u32>; 2] = [None, None];
    // Keep recent snapshots and the original view tick of each pending attack press.
    let mut history: VecDeque<HistoryFrame> = VecDeque::new();
    let mut steps: VecDeque<StepRecord> = VecDeque::new();
    let mut pending_attack_tick: [Option<u32>; 2] = [None, None];
    // Remember the view tick of a pending throw until its wind-up starts.
    let mut pending_throw_tick: [Option<u32>; 2] = [None, None];

    let mut ticker = interval(Duration::from_secs_f32(TICK_SECONDS));
    let mut buffer = [0u8; 2048];

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let now = Instant::now();

                // anyone silent too long has left — free their slot
                let mut left = Vec::new();
                clients.retain(|address, client| {
                    let gone = now.duration_since(client.last_heard) > DISCONNECT_TIMEOUT;
                    if gone {
                        println!("{} ({address}) timed out", client.side.label());
                        left.push(client.side);
                    }
                    !gone
                });
                for side in left {
                    broadcast(&socket, &clients, &ServerMessage::PlayerLeft { side }).await;
                    // the match can't go on one-sided; start over once they're replaced
                    game = MatchState::new(ScrollMode::Free);
                    history.clear();
                    steps.clear();
                    pending_attack_tick = [None, None];
                    pending_throw_tick = [None, None];
                    pending = [Input::default(); 2];
                    ticks_since_win = 0;
                }

                // a stalled connection stands still instead of holding its last keys
                for client in clients.values() {
                    if now.duration_since(client.last_heard) > INPUT_TIMEOUT {
                        pending[client.side.index()] = Input::default();
                        pending_attack_tick[client.side.index()] = None;
                        pending_throw_tick[client.side.index()] = None;
                    }
                }

                // Journal each tick so a late block can replay the match from before it.
                let mut record = None;
                let mut reset_history = false;
                if clients.len() == 2 {
                    record = Some(StepRecord {
                        server_tick: server_tick + 1,
                        before: game.clone(),
                        inputs: pending,
                        attack_seen: pending_attack_tick,
                        throw_seen: pending_throw_tick,
                    });
                    if let Some(winner) = game.winner {
                        if ticks_since_win == 0 {
                            println!("{} wins", winner.label());
                        }
                        ticks_since_win += 1;
                        if ticks_since_win >= RESTART_DELAY_TICKS {
                            println!("Starting a new match");
                            game = MatchState::new(ScrollMode::Free);
                            history.clear();
                            steps.clear();
                            pending = [Input::default(); 2];
                            ticks_since_win = 0;
                            record = None;
                        }
                    } else {
                        reset_history = step_match(
                            &mut game,
                            &terrain,
                            &mut history,
                            server_tick + 1,
                            pending,
                            pending_attack_tick,
                            pending_throw_tick,
                        );
                        // every input received so far went into that step
                        for client in clients.values() {
                            last_applied[client.side.index()] = client.last_seq;
                        }
                    }
                    pending_attack_tick = [None, None];
                    pending_throw_tick = [None, None];
                    clear_presses(&mut pending);
                }

                server_tick += 1;
                // Save the exact state identified by the tick in the outgoing snapshot.
                if clients.len() == 2 {
                    remember_history(&mut history, &game, server_tick);
                    if reset_history {
                        steps.clear();
                        record = None;
                    }
                    if let Some(record) = record {
                        steps.push_back(record);
                        while steps.len() > MAX_REWIND_TICKS as usize + 1 {
                            steps.pop_front();
                        }
                    }
                }

                let snapshot = ServerMessage::Snapshot {
                    server_tick,
                    players: clients.len() as u8,
                    last_input: last_applied,
                    state: game.clone(),
                };
                broadcast(&socket, &clients, &snapshot).await;
            }

            result = socket.recv_from(&mut buffer) => {
                let (length, address) = match result {
                    Ok(received) => received,
                    Err(error) => {
                        // On Windows, sending to a client that has quit makes
                        // the next receive fail with "connection reset". That
                        // isn't fatal — keep serving everyone else.
                        if error.kind() != io::ErrorKind::ConnectionReset {
                            println!("Receive error: {error}");
                        }
                        continue;
                    }
                };

                let message = match from_bytes::<ClientMessage>(&buffer[..length]) {
                    Ok(message) => message,
                    Err(error) => {
                        println!("Unreadable message from {address}: {error}");
                        continue;
                    }
                };

                match message {
                    ClientMessage::Connect => {
                        // already joined — the reply may have been lost, so answer again
                        if let Some(client) = clients.get(&address) {
                            send(&socket, address, &ServerMessage::Connected { side: client.side }).await;
                            continue;
                        }

                        let Some(side) = free_side(&clients) else {
                            let reply = ServerMessage::Rejected { reason: "Server full".into() };
                            send(&socket, address, &reply).await;
                            continue;
                        };

                        clients.insert(address, Client {
                            side,
                            last_heard: Instant::now(),
                            last_seq: None,
                        });
                        // a new game numbers its inputs from 0, so forget the
                        // last player's numbers for this side
                        last_applied[side.index()] = None;
                        println!("{} joined from {address} ({}/2)", side.label(), clients.len());
                        send(&socket, address, &ServerMessage::Connected { side }).await;
                        broadcast(&socket, &clients, &ServerMessage::PlayerJoined { side }).await;

                        // a new pairing starts a fresh match
                        if clients.len() == 2 {
                            println!("Both players here — starting the match");
                            game = MatchState::new(ScrollMode::Free);
                            history.clear();
                            steps.clear();
                            pending_attack_tick = [None, None];
                            pending_throw_tick = [None, None];
                            pending = [Input::default(); 2];
                            ticks_since_win = 0;
                        }
                    }

                    ClientMessage::Input { seq, inputs } => {
                        let Some(client) = clients.get_mut(&address) else {
                            // not joined — most likely the server restarted
                            // under them. Saying so makes them rejoin.
                            let reply = ServerMessage::Rejected { reason: "Not connected".into() };
                            send(&socket, address, &reply).await;
                            continue;
                        };
                        client.last_heard = Instant::now();

                        // The packet holds the client's newest few inputs, oldest
                        // first, ending with number `seq`. Use only the ones not
                        // seen yet: a press in a lost packet still arrives in the
                        // next one, and no press is ever applied twice.
                        let count = inputs.len() as u32;
                        let mut replay_tick: Option<u32> = None;
                        for (offset, input) in inputs.iter().enumerate() {
                            let input_seq = seq.wrapping_sub(count - 1 - offset as u32);
                            if client.last_seq.is_some_and(|last| input_seq <= last) {
                                continue;
                            }
                            // Remember the first new attack press and its original view tick.
                            let side = client.side.index();
                            if input.input.attack && !pending[side].attack {
                                pending_attack_tick[side] = Some(input.seen_tick);
                            }
                            // Keep the first new throw press paired with its original view tick.
                            if input.input.throw && !pending[side].throw {
                                pending_throw_tick[side] = Some(input.seen_tick);
                            }
                            let mut input_now = input.input;
                            // Insert a late block at its estimated action tick, then replay.
                            let same_match_view = history.iter().any(|frame| {
                                frame.server_tick == input.seen_tick
                                    && frame.screen == game.current_screen
                            });
                            if input_now.block && same_match_view {
                                if let Some(tick) = block_action_tick(server_tick, input.seen_tick) {
                                    if let Some(record) = steps
                                        .iter_mut()
                                        .find(|record| record.server_tick == tick)
                                    {
                                        if !record.inputs[side].block {
                                            record.inputs[side].block = true;
                                            replay_tick = Some(replay_tick.map_or(tick, |old| old.min(tick)));
                                        }
                                        input_now.block = false;
                                    }
                                }
                            }
                            merge(&mut pending[side], &input_now);
                            client.last_seq = Some(input_seq);
                        }
                        if let Some(tick) = replay_tick {
                            let winner_before = game.winner;
                            replay_from(&mut game, &terrain, &mut history, &mut steps, tick);
                            if game.winner != winner_before {
                                ticks_since_win = 0;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The first fighter nobody is controlling yet.
fn free_side(clients: &HashMap<SocketAddr, Client>) -> Option<PlayerSide> {
    [PlayerSide::Left, PlayerSide::Right]
        .into_iter()
        .find(|side| clients.values().all(|client| client.side != *side))
}

// Held keys follow the newest input; presses wait for a tick to use them.
fn merge(into: &mut Input, newer: &Input) {
    into.left = newer.left;
    into.right = newer.right;
    into.crouch = newer.crouch;
    into.jump |= newer.jump;
    into.attack |= newer.attack;
    into.block |= newer.block;
    into.throw |= newer.throw;
}

fn clear_presses(pending: &mut [Input; 2]) {
    for input in pending {
        input.jump = false;
        input.attack = false;
        input.block = false;
        input.throw = false;
    }
}

// Return a past defender only for a recent tick on the current screen.
fn historical_target(
    history: &VecDeque<HistoryFrame>,
    game: &MatchState,
    seen_tick: Option<u32>,
    server_tick: u32,
    attacker: usize,
) -> Option<FighterState> {
    let seen_tick = seen_tick?;
    if seen_tick > server_tick || server_tick - seen_tick > MAX_REWIND_TICKS {
        return None;
    }

    history
        .iter()
        .find(|frame| {
            frame.server_tick == seen_tick && frame.screen == game.current_screen
        })
        .map(|frame| frame.fighters[1 - attacker].clone())
}

// Run one authoritative tick using the same rewind rules as normal online play.
fn step_match(
    game: &mut MatchState,
    terrain: &Terrain,
    history: &mut VecDeque<HistoryFrame>,
    tick: u32,
    inputs: [Input; 2],
    attack_seen: [Option<u32>; 2],
    throw_seen: [Option<u32>; 2],
) -> bool {
    let prior_tick = tick - 1;
    let rewound = std::array::from_fn(|attacker| {
        historical_target(history, game, attack_seen[attacker], prior_tick, attacker)
    });

    // Select the defender state matching each flying sword's delayed flight tick.
    let rewound_swords: Vec<(u32, FighterState)> = game
        .swords
        .iter()
        .filter_map(|sword| {
            if sword.rewind_ticks == 0 {
                return None;
            }
            let target_tick = tick.checked_sub(sword.rewind_ticks)?;
            let defender = historical_target(
                history,
                game,
                Some(target_tick),
                prior_tick,
                sword.owner.index(),
            )?;
            Some((sword.id, defender))
        })
        .collect();
    let throwing_before = [
        game.fighters[0].throw_ticks.is_some(),
        game.fighters[1].throw_ticks.is_some(),
    ];
    let health_before = [game.fighters[0].health, game.fighters[1].health];

    game.step_with_combat_rewind(inputs, terrain, rewound, &rewound_swords);

    // Carry a valid throw's bounded delay through its wind-up.
    for index in 0..2 {
        if inputs[index].throw
            && !throwing_before[index]
            && game.fighters[index].throw_ticks.is_some()
        {
            game.throw_rewind_ticks[index] = throw_seen[index]
                .and_then(|seen| prior_tick.checked_sub(seen))
                .filter(|delay| *delay <= MAX_REWIND_TICKS)
                .unwrap_or(0);
        }
    }

    // A new life or screen ends the previous rewind window.
    let changed = game.screen_changed_this_tick
        || (0..2).any(|index| game.fighters[index].health > health_before[index]);
    if changed {
        history.clear();
        game.throw_rewind_ticks = [0; 2];
        for sword in &mut game.swords {
            sword.rewind_ticks = 0;
        }
    }
    changed
}

// Keep enough fighter history for both a rollback and its historical hit checks.
fn remember_history(history: &mut VecDeque<HistoryFrame>, game: &MatchState, tick: u32) {
    history.push_back(HistoryFrame {
        server_tick: tick,
        screen: game.current_screen,
        fighters: game.fighters.clone(),
    });
    while history.len() > HISTORY_TICKS {
        history.pop_front();
    }
}

// Estimate when a block was pressed using half the snapshot's round-trip age.
fn block_action_tick(server_tick: u32, seen_tick: u32) -> Option<u32> {
    let age = server_tick.checked_sub(seen_tick)?;
    if age == 0 || age > 2 * MAX_REWIND_TICKS {
        return None;
    }
    server_tick.checked_sub(age.div_ceil(2))
}

// Rebuild all recent authoritative states after inserting a late block input.
fn replay_from(
    game: &mut MatchState,
    terrain: &Terrain,
    history: &mut VecDeque<HistoryFrame>,
    steps: &mut VecDeque<StepRecord>,
    first_tick: u32,
) {
    let Some(start) = steps.iter().position(|record| record.server_tick == first_tick) else {
        return;
    };
    let mut replay_game = steps[start].before.clone();
    let mut replay_history: VecDeque<HistoryFrame> = history
        .iter()
        .filter(|frame| frame.server_tick < first_tick)
        .cloned()
        .collect();
    let mut last_reset = None;

    // Recalculate melee, swords, health, deaths, and arena state in tick order.
    for record in steps.iter_mut().skip(start) {
        record.before = replay_game.clone();
        if !replay_game.is_over()
            && step_match(
                &mut replay_game,
                terrain,
                &mut replay_history,
                record.server_tick,
                record.inputs,
                record.attack_seen,
                record.throw_seen,
            )
        {
            last_reset = Some(record.server_tick);
        }
        remember_history(&mut replay_history, &replay_game, record.server_tick);
    }

    *game = replay_game;
    *history = replay_history;
    if let Some(tick) = last_reset {
        steps.retain(|record| record.server_tick > tick);
    }
}

async fn send(socket: &UdpSocket, address: SocketAddr, message: &ServerMessage) {
    if let Ok(bytes) = to_allocvec(message) {
        let _ = socket.send_to(&bytes, address).await;
    }
}

async fn broadcast(socket: &UdpSocket, clients: &HashMap<SocketAddr, Client>, message: &ServerMessage) {
    let Ok(bytes) = to_allocvec(message) else {
        return;
    };
    for address in clients.keys() {
        let _ = socket.send_to(&bytes, *address).await;
    }
}
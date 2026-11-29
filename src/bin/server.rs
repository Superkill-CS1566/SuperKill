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

/// Store only the state needed to check past melee targets.
struct HistoryFrame {
    server_tick: u32,
    screen: usize,
    fighters: [FighterState; 2],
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

    let terrain = Terrain::generate(ONLINE_LEVEL, DEFAULT_SEED);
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

                // the match only runs with both players here
                if clients.len() == 2 {
                    if let Some(winner) = game.winner {
                        if ticks_since_win == 0 {
                            println!("{} wins", winner.label());
                        }
                        ticks_since_win += 1;
                        if ticks_since_win >= RESTART_DELAY_TICKS {
                            println!("Starting a new match");
                            game = MatchState::new(ScrollMode::Free);
                            history.clear();
                            pending_attack_tick = [None, None];
                            pending_throw_tick = [None, None];
                            ticks_since_win = 0;
                        }
                    } else {
                        // Choose each new attack's past target before advancing the live match.
                        let rewound = std::array::from_fn(|attacker| {
                            historical_target(
                                &history,
                                &game,
                                pending_attack_tick[attacker],
                                server_tick,
                                attacker,
                            )
                        });
                        // Match each flying sword to the defender state at its delayed flight tick.
                        let rewound_swords: Vec<(u32, FighterState)> = game
                            .swords
                            .iter()
                            .filter_map(|sword| {
                                if sword.rewind_ticks == 0 {
                                    return None;
                                }
                                let target_tick = server_tick
                                    .checked_add(1)?
                                    .checked_sub(sword.rewind_ticks)?;
                                let defender = historical_target(
                                    &history,
                                    &game,
                                    Some(target_tick),
                                    server_tick,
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

                        game.step_with_combat_rewind(pending, &terrain, rewound, &rewound_swords);

                        // Save the input delay only when a throw actually starts.
                        for index in 0..2 {
                            if pending[index].throw
                                && !throwing_before[index]
                                && game.fighters[index].throw_ticks.is_some()
                            {
                                game.throw_rewind_ticks[index] = pending_throw_tick[index]
                                    .and_then(|seen| server_tick.checked_sub(seen))
                                    .filter(|delay| *delay <= MAX_REWIND_TICKS)
                                    .unwrap_or(0);
                            }
                        }

                        // A respawn or screen transition starts a new history window.
                        if game.screen_changed_this_tick
                            || (0..2).any(|i| game.fighters[i].health > health_before[i])
                        {
                            history.clear();
                            // Old swords cannot use history from a new life or screen.
                            game.throw_rewind_ticks = [0; 2];
                            for sword in &mut game.swords {
                                sword.rewind_ticks = 0;
                            }
                        }
                        pending_attack_tick = [None, None];
                        pending_throw_tick = [None, None];
                        clear_presses(&mut pending);
                        // every input received so far went into that step
                        for client in clients.values() {
                            last_applied[client.side.index()] = client.last_seq;
                        }
                    }
                }

                server_tick += 1;
                // Save the exact state identified by the tick in the outgoing snapshot.
                if clients.len() == 2 {
                    history.push_back(HistoryFrame {
                        server_tick,
                        screen: game.current_screen,
                        fighters: game.fighters.clone(),
                    });
                    while history.len() > MAX_REWIND_TICKS as usize + 1 {
                        history.pop_front();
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
                            merge(&mut pending[side], &input.input);
                            client.last_seq = Some(input_seq);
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

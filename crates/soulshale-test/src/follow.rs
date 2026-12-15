//! Whether the players of a session replay follow their recorded moves (`"follow_moves":
//! true`, set by [`crate::session`]).
//!
//! A server takes a client's move as it is (`absSnapTo`) unless it rejects it (moved too
//! quickly, moved wrongly, into a block): then it teleports the player back. A replayed player
//! whose moves the server keeps rejecting, because the replay lost something the real session
//! had (a block the player mined, the held item that mined it), stands still or walks
//! elsewhere while the recording walks on, and a comparison from there on compares a session
//! that never happened. [`stray`] finds that in Vanilla's trace: a player whose position stays
//! off its recorded moves for [`STRAY_MOVES`] moves in a row. Single rejected moves (a server
//! teleport the client acknowledged later) do not count.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;

use crate::trace::Trace;

/// The scenario key that asks for the check.
pub const FOLLOW_MOVES: &str = "follow_moves";
/// Blocks a player's position may be off the position of its move in that tick.
pub const TOLERANCE: f64 = 0.01;
/// Moves in a row off their recorded position that make a replay stray (one second of
/// walking).
pub const STRAY_MOVES: u32 = 20;

/// The client's move packets whose position the server takes as it is.
const PLAYER_MOVES: &[&str] = &["move_player_pos", "move_player_pos_rot"];

/// A player that did not follow its recorded moves.
#[derive(Clone, Debug, PartialEq)]
pub struct Stray {
    pub player: String,
    /// The tick of the first move it did not follow.
    pub tick: u32,
    /// Where it was then, and where the move put it in the recording.
    pub at: Option<[f64; 3]>,
    pub recorded: [f64; 3],
    /// The most blocks it was off in the [`STRAY_MOVES`] moves.
    pub off: f64,
}

impl fmt::Display for Stray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some([x, y, z]) = self.at else {
            return write!(
                f,
                "{} does not follow its recorded moves from tick {} on: player missing from the replay during recorded movement",
                self.player, self.tick
            );
        };
        let [rx, ry, rz] = self.recorded;
        write!(
            f,
            "{} does not follow its recorded moves from tick {} on: {STRAY_MOVES} moves in a \
             row off by up to {:.3} blocks (at {x:.3} {y:.3} {z:.3} instead of {rx:.3} {ry:.3} \
             {rz:.3}); the server rejected them, the replay lost what the session had there",
            self.player, self.tick, self.off
        )
    }
}

/// The first player (by tick) of `scenario` that strays from its recorded moves in `trace`;
/// `None` for a scenario without [`FOLLOW_MOVES`].
pub fn stray(scenario: &Value, trace: &Trace) -> Option<Stray> {
    if !scenario[FOLLOW_MOVES].as_bool().unwrap_or(false) {
        return None;
    }
    // The last recorded position of each player's moves per tick.
    let mut moves: BTreeMap<&str, BTreeMap<u32, [f64; 3]>> = BTreeMap::new();
    for a in scenario["actions"].as_array().into_iter().flatten() {
        let (Some(player), Some(packet), Some(data), Some(tick)) = (
            a["entity"].as_str(),
            a["packet"].as_str(),
            a["data"].as_str(),
            a["tick"].as_u64().and_then(|t| u32::try_from(t).ok()),
        ) else {
            continue;
        };
        if PLAYER_MOVES.contains(&packet)
            && let Some(p) = crate::session::leading_position(data)
        {
            moves.entry(player).or_default().insert(tick, clamped(p));
        }
    }
    moves
        .into_iter()
        .filter_map(|(player, moves)| player_stray(player, &moves, trace))
        .min_by_key(|s| s.tick)
}

/// The first stray of `player` with the recorded `moves` in `trace`.
fn player_stray(player: &str, moves: &BTreeMap<u32, [f64; 3]>, trace: &Trace) -> Option<Stray> {
    let mut run: Option<Stray> = None;
    let mut count = 0;
    for (&tick, &recorded) in moves {
        let at = trace
            .frames
            .binary_search_by_key(&tick, |f| f.tick)
            .ok()
            .and_then(|i| {
                trace.frames[i]
                    .entities
                    .iter()
                    .find(|e| e.name() == Some(player))
            })
            .map(|e| e.pos);
        let off = at.map_or(0.0, |at| {
            (0..3).fold(0.0_f64, |m, i| m.max((at[i] - recorded[i]).abs()))
        });
        // After an early death the player can disappear from the trace while the
        // recording still moves. Those moves were rejected too.
        if at.is_some() && off <= TOLERANCE {
            (run, count) = (None, 0);
            continue;
        }
        count += 1;
        let s = run.get_or_insert(Stray {
            player: player.to_owned(),
            tick,
            at,
            recorded,
            off,
        });
        s.off = s.off.max(off);
        if count >= STRAY_MOVES {
            return run;
        }
    }
    None
}

/// `p` clamped like Vanilla's `handlePlayerPositionChange` (`clampHorizontal`,
/// `clampVertical`).
fn clamped(p: [f64; 3]) -> [f64; 3] {
    const HORIZONTAL: f64 = 3.0e7;
    const VERTICAL: f64 = 2.0e7;
    [
        p[0].clamp(-HORIZONTAL, HORIZONTAL),
        p[1].clamp(-VERTICAL, VERTICAL),
        p[2].clamp(-HORIZONTAL, HORIZONTAL),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace::{EntityObs, Frame};
    use serde_json::json;
    use soulshale_base::BlockPos;

    /// A replay of `ticks` moves one block a tick along x, and its trace where the player
    /// stands still from tick `stuck` on.
    fn replay(ticks: u32, stuck: u32) -> (Value, Trace) {
        let x = |t: u32| f64::from(t.min(stuck));
        let actions: Vec<Value> = (1..=ticks)
            .map(|t| {
                let mut data = String::new();
                for c in [f64::from(t), 64.0, 0.5] {
                    data.extend(c.to_be_bytes().iter().map(|b| format!("{b:02x}")));
                }
                data.push_str("01");
                json!({"tick": t, "op": "packet", "entity": "p0",
                       "packet": "move_player_pos", "data": data})
            })
            .collect();
        let mut trace = Trace::new(BlockPos::default(), BlockPos::default());
        trace.frames = (0..=ticks)
            .map(|t| {
                let mut detail = serde_json::Map::new();
                detail.insert("name".to_owned(), json!("p0"));
                Frame {
                    tick: t,
                    entities: vec![EntityObs {
                        kind: "minecraft:player".to_owned(),
                        pos: [x(t), 64.0, 0.5],
                        motion: [0.0; 3],
                        detail: Some(detail),
                    }],
                    ..Frame::default()
                }
            })
            .collect();
        (json!({FOLLOW_MOVES: true, "actions": actions}), trace)
    }

    #[test]
    fn a_player_stuck_for_a_second_strays_from_its_first_rejected_move() {
        let (scenario, trace) = replay(100, 40);
        let stray = stray(&scenario, &trace).expect("strays");
        assert_eq!((stray.player.as_str(), stray.tick), ("p0", 41));
        assert_eq!(stray.at, Some([40.0, 64.0, 0.5]));
        assert_eq!(stray.recorded, [41.0, 64.0, 0.5]);
        let mut missing = trace;
        for frame in &mut missing.frames[41..] {
            frame.entities.clear();
        }
        let absent = super::stray(&scenario, &missing).expect("missing player");
        assert_eq!((absent.tick, absent.at), (41, None));
    }

    #[test]
    fn short_rejections_and_unflagged_scenarios_pass() {
        let (scenario, trace) = replay(40 + STRAY_MOVES - 1, 40);
        assert_eq!(
            stray(&scenario, &trace),
            None,
            "fewer moves than STRAY_MOVES"
        );
        let (mut scenario, trace) = replay(100, 40);
        scenario[FOLLOW_MOVES] = json!(false);
        assert_eq!(stray(&scenario, &trace), None, "not asked for");
    }
}

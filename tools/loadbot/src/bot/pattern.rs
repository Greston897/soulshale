//! The movement patterns of real players: zigzag, circling, back and forth, elytra glides,
//! hops (server teleports) and looking around ([`Movement`]'s pattern modes).

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

use super::{NEAR, Rng, climb};
use crate::{Metrics, Movement};

/// Zigzag: the angle left and right of the heading, in degrees.
const ZIGZAG_ANGLE: f64 = 45.0;
/// Circle: how far ahead on the circle the bot heads, in radians.
const CIRCLE_LEAD: f64 = 0.3;
/// Glide: the mean speed (elytra with rockets), how much a dive changes it (a share of the
/// mean) and the length of one dive and climb, in seconds.
const GLIDE_SPEED: f64 = 33.5;
const GLIDE_DIVE: f64 = 0.6;
const GLIDE_PERIOD: f64 = 20.0;
/// Glide and look: the fastest turn in degrees per second, and the most its rate changes per
/// tick.
const GLIDE_TURN: f64 = 30.0;
const LOOK_TURN: f64 = 120.0;
const TURN_JITTER: f64 = 2.0;
/// Look: the pitch swings by this many degrees up and down.
const LOOK_PITCH: f64 = 40.0;

/// The state of a pattern mode, from the tick it started.
pub(super) struct Pattern {
    since: Instant,
    /// The heading when the mode started: the axis of the zigzag and of back and forth.
    base_yaw: f64,
    /// Back and forth: 1 out, -1 back.
    dir: f64,
    /// Glide and look: the turn rate in degrees per second.
    turn_rate: f64,
    /// Glide: where in its dive this bot starts (bots dive at different times).
    dive_phase: f64,
    pitch: f64,
    /// Hop: the next jump.
    next_hop: Option<tokio::time::Instant>,
    /// Hop: the last jump, until every chunk near the bot arrived.
    hop_at: Option<Instant>,
    /// Hop: the `/tp` command to send with this tick.
    command: Option<String>,
    /// Hop: the server's teleport answering the bot's `/tp` has not come yet.
    awaiting_teleport: bool,
}

impl Pattern {
    pub(super) fn new(yaw: f64, movement: Movement, rng: &mut Rng) -> Self {
        let mut p = Pattern {
            since: Instant::now(),
            base_yaw: yaw,
            dir: 1.0,
            turn_rate: 0.0,
            dive_phase: 0.0,
            pitch: 0.0,
            next_hop: None,
            hop_at: None,
            command: None,
            awaiting_teleport: false,
        };
        p.restart(yaw, movement, rng);
        p
    }

    /// A new mode starts with heading `yaw`.
    pub(super) fn restart(&mut self, yaw: f64, movement: Movement, rng: &mut Rng) {
        self.since = Instant::now();
        self.base_yaw = yaw;
        self.dir = 1.0;
        self.turn_rate = 0.0;
        self.dive_phase = rng.next_f64() * TAU;
        self.pitch = 0.0;
        self.hop_at = None;
        self.command = None;
        self.awaiting_teleport = false;
        // The first hop of each bot at a random time within the interval: hops spread.
        self.next_hop = match movement {
            Movement::Hop { every, .. } => {
                Some(tokio::time::Instant::now() + Duration::from_secs_f64(every * rng.next_f64()))
            }
            _ => None,
        };
    }

    /// The command a hop sends with this tick (the bot must be op).
    pub(super) fn take_command(&mut self) -> Option<String> {
        self.command.take()
    }

    /// A server teleport arrived: whether it answers a hop's `/tp` (no setback).
    pub(super) fn teleported(&mut self) -> bool {
        std::mem::take(&mut self.awaiting_teleport)
    }

    /// The pitch to send.
    pub(super) fn pitch(&self) -> f32 {
        self.pitch as f32
    }

    /// One tick of a pattern mode: turns `yaw`, hops, and returns the speed of this tick's move
    /// in blocks per tick; `None` for the other modes.
    pub(super) fn step(
        &mut self,
        movement: Movement,
        rng: &mut Rng,
        home: (f64, f64),
        yaw: &mut f64,
        (x, y, z): (&mut f64, &mut f64, &mut f64),
    ) -> Option<f64> {
        let seconds = self.since.elapsed().as_secs_f64();
        Some(match movement {
            Movement::Zigzag { speed, period } => {
                let left = ((seconds / period) as u64).is_multiple_of(2);
                *yaw = self.base_yaw + if left { ZIGZAG_ANGLE } else { -ZIGZAG_ANGLE };
                climb(y, speed / 20.0)
            }
            Movement::Circle { speed, radius } => {
                let around = (*z - home.1).atan2(*x - home.0) + CIRCLE_LEAD;
                let (tx, tz) = (
                    home.0 + radius * around.cos(),
                    home.1 + radius * around.sin(),
                );
                *yaw = (-(tx - *x)).atan2(tz - *z).to_degrees();
                climb(y, speed / 20.0)
            }
            Movement::BackForth { speed, length } => {
                let rad = self.base_yaw.to_radians();
                let along = (*x - home.0) * -rad.sin() + (*z - home.1) * rad.cos();
                if along >= length && self.dir > 0.0 || along <= 0.0 && self.dir < 0.0 {
                    self.dir = -self.dir;
                }
                *yaw = if self.dir > 0.0 {
                    self.base_yaw
                } else {
                    self.base_yaw + 180.0
                };
                climb(y, speed / 20.0)
            }
            Movement::Glide => {
                self.turn(rng, GLIDE_TURN, yaw);
                let dive = (TAU * seconds / GLIDE_PERIOD + self.dive_phase).sin();
                self.pitch = dive * 30.0;
                climb(y, GLIDE_SPEED * (1.0 + GLIDE_DIVE * dive) / 20.0)
            }
            Movement::Look => {
                self.turn(rng, LOOK_TURN, yaw);
                self.pitch = LOOK_PITCH * (TAU * seconds / 7.0 + self.dive_phase).sin();
                0.0
            }
            Movement::Hop { distance, every } => {
                if let Some(at) = self.next_hop
                    && tokio::time::Instant::now() >= at
                {
                    self.next_hop = Some(at + Duration::from_secs_f64(every));
                    let a = rng.next_f64() * TAU;
                    // A server teleport, as for `/tp`, a pearl or a portal: the server moves
                    // the player, the bot follows its position packet.
                    self.command = Some(format!(
                        "/tp @s ~{:.0} ~ ~{:.0}",
                        distance * a.cos(),
                        distance * a.sin()
                    ));
                    self.awaiting_teleport = true;
                    self.hop_at = Some(Instant::now());
                }
                climb(y, 0.0)
            }
            _ => return None,
        })
    }

    /// Drifts the turn rate (at most `max` degrees per second) and turns `yaw` by it.
    fn turn(&mut self, rng: &mut Rng, max: f64, yaw: &mut f64) {
        self.turn_rate = (self.turn_rate + rng.range(-TURN_JITTER, TURN_JITTER) * max / GLIDE_TURN)
            .clamp(-max, max);
        *yaw += self.turn_rate / 20.0;
    }

    /// After a hop: once every chunk within [`NEAR`] of `center` is there, the time since the
    /// hop goes to `hop_ms`.
    pub(super) fn hop_arrived(
        &mut self,
        loaded: &HashMap<(i32, i32), Instant>,
        center: (i32, i32),
        metrics: &Metrics,
    ) {
        let Some(at) = self.hop_at else {
            return;
        };
        let all = (-NEAR..=NEAR).all(|dz| {
            (-NEAR..=NEAR).all(|dx| loaded.contains_key(&(center.0 + dx, center.1 + dz)))
        });
        if all {
            self.hop_at = None;
            if let Ok(mut v) = metrics.hop_ms.lock() {
                v.push(at.elapsed().as_secs_f64() * 1e3);
            }
        }
    }
}

//! The walk of the entity phase and the players' ticks, serial or in lanes
//! (`docs/architecture/entity-lanes.md`).
//!
//! [`WorldMobs::walk`] is the one walk: every unit (a root of the tick order with its
//! passengers) ticks through [`WorldMobs::tick_one`], and after every unit its drops enter the
//! world. The serial walk runs it over the whole tick order. A *round*
//! ([`WorldMobs::walk_in_lanes`]) runs it at the same time in several *runners*: the main lane
//! on the world's thread with everything the planner ([`plan`]) keeps there, and lanes on tick
//! helpers, each with a level, mob state and survival state of its own over its territory.
//! The shared streams go from unit to unit in walk order (`soulshale_base::order`) and every
//! output is merged in walk order at the end, so the result is the serial walk's to the bit.
//! What a lane reaches beyond its territory is an *escape* (the reach data missed a case): it
//! is counted, logged, and stops rounds of the world for a while.
//!
//! The players' ticks ([`WorldMobs::player_ticks`]) run in rounds of the same machine
//! ([`WorldMobs::round`], a [`RoundPhase`] each): the planner's territories with the players
//! as the units, in player order.

mod boundary;
mod plan;
mod reach;

use soulshale_platform::time::{Duration, Instant};
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_base::order::{DONE, Runner, Sequencer};
use soulshale_game::entities::Entities;
use soulshale_game::lanes::streams;
use soulshale_game::level::Level;
use soulshale_game::mob::MobContext;
use soulshale_game::riding::Walk;
use soulshale_plugin_host::{OnEscape, RoundThread};
use soulshale_world::entity::EntityId;

use self::plan::{Plan, Unit};
use super::WorldMobs;
use super::entity_phase::{PhaseRun, Shared, TntLeft};
use super::vehicle_input::stop_riding_in_walk;
use crate::compute::Compute;
use crate::global::Global;
use crate::survival::{PlayerTicks, PlayerTicksOut, PortalRequests, RoundEffects, WorldSurvival};

/// Units that must be able to tick apart from the main lane for a round to pay off (an
/// estimate: about 0.5 ms of entity ticks).
const MIN_LANE_UNITS: usize = 48;

/// The cells (4 × 4 chunks) of each lane of a forced split.
#[cfg(feature = "test-support")]
type ForcedLanes = Vec<Vec<(i32, i32)>>;

#[cfg(feature = "test-support")]
thread_local! {
    /// The lanes' cells of this thread's rounds instead of the planner's ([`force_lanes`]).
    static FORCED: std::cell::RefCell<Option<ForcedLanes>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the entity rounds of the worlds this thread ticks give lane `k` the cells (4 × 4
/// chunks) of `lanes[k]` and the main lane everything else, instead of the planner's split;
/// `None` returns to the planner. For tests that put the ends of a link or transfer into
/// different runners on purpose: such an access must escape.
#[cfg(feature = "test-support")]
pub fn force_lanes(lanes: Option<ForcedLanes>) {
    FORCED.with(|f| *f.borrow_mut() = lanes);
}

/// The escape count of a round's plugin events and the handler its runner threads count them
/// with ([`RoundThread`]).
fn plugin_escapes() -> (Arc<AtomicU32>, OnEscape) {
    let count = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&count);
    let on_escape: OnEscape = Arc::new(move |what| {
        soulshale_base::order::escape(what);
        counted.fetch_add(1, Ordering::Relaxed);
    });
    (count, on_escape)
}

/// Ticks without rounds after a round escaped.
const ESCAPE_BACKOFF: u32 = 1200;

/// Ticks without planning a phase after the planner found too little to tick apart in it or
/// its last round took longer than the phase serially ([`Payoff`]).
const PLAN_BACKOFF: u32 = 40;

/// Ticks without a round after which the entities leave their cell partitions again.
const UNPARTITION_AFTER: u32 = 1200;

/// Players that must be able to tick apart from the main lane for a round of the players'
/// ticks to pay off (an estimate: about 0.2 ms of player ticks).
const MIN_LANE_PLAYERS: usize = 16;

/// The phases that tick in lane rounds.
#[derive(Clone, Copy, Debug)]
enum PhaseKind {
    /// The entity walk ([`WorldMobs::walk`]).
    Walk = 0,
    /// The players' ticks ([`WorldSurvival::tick_player_units`]).
    Players = 1,
}

/// The lane rounds of a world's entity walk and players' ticks
/// (`performance.region-threading.entity-lanes`).
#[derive(Debug)]
pub(super) struct Lanes {
    /// The rule.
    pub(super) enabled: bool,
    /// Units that must be able to tick apart for a round of the walk ([`MIN_LANE_UNITS`]).
    pub(super) min_units: usize,
    /// Players that must be able to tick apart for a round of the players' ticks
    /// ([`MIN_LANE_PLAYERS`]).
    pub(super) min_players: usize,
    /// Ticks left without rounds after an escape.
    escape_backoff: u32,
    /// Per phase ([`PhaseKind`]), ticks left without planning after a plan without enough
    /// units or a round that did not pay off.
    plan_backoff: [u32; 2],
    /// Per phase, its serial time per unit against which its rounds are judged.
    payoff: [Payoff; 2],
    /// Whether a round that did not pay off stops the phase's rounds for a while (tests turn
    /// it off to run rounds whenever anything can tick apart).
    judge_payoff: bool,
    /// Ticks since the last round.
    idle: u32,
    /// Whether the rounds put the entities into cell partitions (and take them out again).
    partitioned: bool,
    /// The rounds and their escapes since the world started.
    stats: LaneStats,
}

/// The lane rounds of a world since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneStats {
    /// Rounds of the entity walk.
    pub walk_rounds: u64,
    /// The units of those rounds, and those of them that ticked in a lane (not the main lane).
    pub walk_units: u64,
    pub walk_units_apart: u64,
    /// Rounds of the players' ticks.
    pub player_rounds: u64,
    /// The players of those rounds, and those of them that ticked in a lane.
    pub players: u64,
    pub players_apart: u64,
    /// The escapes of all rounds.
    pub escapes: u64,
}

impl LaneStats {
    /// What happened since `start` (an earlier copy).
    #[must_use]
    pub fn since(self, start: LaneStats) -> LaneStats {
        // Every field, so that a new one needs a decision here.
        let LaneStats {
            walk_rounds,
            walk_units,
            walk_units_apart,
            player_rounds,
            players,
            players_apart,
            escapes,
        } = self;
        LaneStats {
            walk_rounds: walk_rounds.saturating_sub(start.walk_rounds),
            walk_units: walk_units.saturating_sub(start.walk_units),
            walk_units_apart: walk_units_apart.saturating_sub(start.walk_units_apart),
            player_rounds: player_rounds.saturating_sub(start.player_rounds),
            players: players.saturating_sub(start.players),
            players_apart: players_apart.saturating_sub(start.players_apart),
            escapes: escapes.saturating_sub(start.escapes),
        }
    }

    /// Adds `other`'s counts (another world's).
    pub fn add(&mut self, other: LaneStats) {
        let LaneStats {
            walk_rounds,
            walk_units,
            walk_units_apart,
            player_rounds,
            players,
            players_apart,
            escapes,
        } = other;
        self.walk_rounds += walk_rounds;
        self.walk_units += walk_units;
        self.walk_units_apart += walk_units_apart;
        self.player_rounds += player_rounds;
        self.players += players;
        self.players_apart += players_apart;
        self.escapes += escapes;
    }
}

/// Whether the rounds of a phase pay off: the phase's serial time per unit, measured in the
/// ticks without a round, against a round's time from its planning to its end. The rounds are
/// exact either way; this only decides whether they are worth their cost (planning, lending
/// and merging grow with all units, not only those that tick apart).
#[derive(Clone, Copy, Debug, Default)]
struct Payoff {
    /// The phase's serial nanoseconds per unit (a moving average); `None` before the first
    /// serial tick.
    serial_ns: Option<f64>,
}

impl Payoff {
    /// Weight of the newest serial tick in the average.
    const WEIGHT: f64 = 0.125;

    /// Notes a serial tick of `units` that took `took`.
    fn serial(&mut self, units: usize, took: Duration) {
        if units == 0 {
            return;
        }
        let ns = took.as_nanos() as f64 / units as f64;
        self.serial_ns = Some(
            self.serial_ns
                .map_or(ns, |old| old + (ns - old) * Self::WEIGHT),
        );
    }

    /// Whether a round of `units` that took `took` was faster than the phase serially.
    fn paid(&self, units: usize, took: Duration) -> bool {
        self.serial_ns
            .is_none_or(|ns| (took.as_nanos() as f64) < ns * units as f64)
    }
}

impl Lanes {
    pub(super) fn new(enabled: bool) -> Lanes {
        Lanes {
            enabled,
            min_units: MIN_LANE_UNITS,
            min_players: MIN_LANE_PLAYERS,
            escape_backoff: 0,
            plan_backoff: [0; 2],
            payoff: [Payoff::default(); 2],
            judge_payoff: true,
            idle: 0,
            partitioned: false,
            stats: LaneStats::default(),
        }
    }

    /// The rounds and their escapes since the world started.
    pub(super) fn stats(&self) -> LaneStats {
        self.stats
    }

    /// A lane's copy: no rounds of its own.
    fn lend() -> Lanes {
        Lanes::new(false)
    }

    /// Tests: rounds on (whatever the configuration says), whenever at least `units` units
    /// (in the players' ticks: players) can tick apart, whether they pay off or not.
    pub(super) fn set_min_units(&mut self, units: usize) {
        self.enabled = true;
        self.min_units = units.max(1);
        self.min_players = units.max(1);
        self.judge_payoff = false;
    }

    /// Notes a tick in which the walk ticked its `units` serially in `took`.
    pub(super) fn walk_ran_serially(&mut self, units: usize, took: Duration) {
        if self.enabled {
            self.payoff[PhaseKind::Walk as usize].serial(units, took);
        }
    }

    /// A tick without a round: the entities leave the cell partitions the rounds made after a
    /// while (the store behaves the same either way, partitioned only costs).
    fn idle(&mut self, level: &mut Level) {
        self.idle = self.idle.saturating_add(1);
        if self.partitioned && self.idle >= UNPARTITION_AFTER {
            level.entities.set_partitioned(false);
            self.partitioned = false;
        }
    }
}

/// What every runner of a round owns: a level, mob state and survival state over its
/// territory (the main lane: the world's own).
struct LaneParts {
    level: Level,
    mobs: WorldMobs,
    survival: WorldSurvival,
}

/// A phase that ticks in lane rounds ([`WorldMobs::round`]): the entity walk ([`EntityWalk`]) or
/// the players' ticks ([`Players`]). The round lends every lane its [`LaneParts`]; the phase
/// runs the units of each runner on them and adds what it keeps of its own.
trait RoundPhase {
    /// What a lane's runner gets of the phase.
    type Lane: Send;
    /// What a lane's runner gives back to the phase.
    type Back: Send;
    /// Which phase this is.
    const KIND: PhaseKind;
    /// What the runners do with the effects of their units.
    const EFFECTS: RoundEffects;
    /// The main lane's survival state, and the server.
    fn survival(&mut self) -> (&mut WorldSurvival, &Global);
    /// Hands the phase's own ordered states to the round.
    fn begin(&mut self, sequencer: &Sequencer);
    /// What a lane gets.
    fn lend(&self) -> Self::Lane;
    /// The main lane's units, on the world's thread.
    fn run_main(
        &mut self,
        mobs: &mut WorldMobs,
        level: &mut Level,
        units: &[Unit],
        runner: &Runner,
    );
    /// A lane's units, on its tick helper.
    fn run_lane(
        lane: Self::Lane,
        parts: &mut LaneParts,
        units: &[Unit],
        runner: &Runner,
    ) -> Self::Back;
    /// Takes the lanes' backs (in lane order) and the phase's ordered states back. Returns
    /// the escapes.
    fn end(&mut self, backs: Vec<Self::Back>, sequencer: &Sequencer) -> u32;
}

/// The entity walk as a [`RoundPhase`].
struct EntityWalk<'r, 'a> {
    run: &'r mut PhaseRun<'a>,
}

/// What a lane of the walk gets: the shared run, its copy of the TNT limit and its own
/// entity times.
struct WalkLane<'a> {
    shared: Shared<'a>,
    tnt: Option<TntLeft>,
    profile: Option<crate::profiler::EntityProfile>,
}

impl<'a> RoundPhase for EntityWalk<'_, 'a> {
    type Lane = WalkLane<'a>;
    type Back = Option<crate::profiler::EntityProfile>;
    const KIND: PhaseKind = PhaseKind::Walk;
    const EFFECTS: RoundEffects = RoundEffects::Settled;

    fn survival(&mut self) -> (&mut WorldSurvival, &Global) {
        (self.run.survival, self.run.global)
    }

    fn begin(&mut self, sequencer: &Sequencer) {
        if let Some(tnt) = &mut self.run.tnt_left {
            tnt.hand_in(sequencer);
        }
    }

    fn lend(&self) -> WalkLane<'a> {
        WalkLane {
            shared: self.run.shared(),
            tnt: self
                .run
                .tnt_left
                .as_ref()
                .map(soulshale_base::order::Ordered::lane_copy),
            profile: self
                .run
                .profile
                .as_ref()
                .map(|_| crate::profiler::EntityProfile::default()),
        }
    }

    fn run_main(
        &mut self,
        mobs: &mut WorldMobs,
        level: &mut Level,
        units: &[Unit],
        runner: &Runner,
    ) {
        mobs.run_units(level, self.run, units, runner);
    }

    fn run_lane(
        lane: WalkLane<'a>,
        parts: &mut LaneParts,
        units: &[Unit],
        runner: &Runner,
    ) -> Self::Back {
        let WalkLane {
            shared,
            tnt,
            profile,
        } = lane;
        let mut run = shared.run(&mut parts.survival, tnt, profile);
        parts
            .mobs
            .run_units(&mut parts.level, &mut run, units, runner);
        run.profile.take()
    }

    fn end(&mut self, backs: Vec<Self::Back>, sequencer: &Sequencer) -> u32 {
        for profile in backs {
            if let (Some(main), Some(lane)) = (&mut self.run.profile, profile) {
                main.absorb(lane);
            }
        }
        if let Some(tnt) = &mut self.run.tnt_left {
            tnt.finish(sequencer);
        }
        0
    }
}

/// The players' ticks as a [`RoundPhase`]: every runner ticks its players in player order
/// ([`WorldSurvival::tick_player_units`]); what they leave for after the phase is merged in
/// player order into `out`.
struct Players<'r, 'a> {
    survival: &'r mut WorldSurvival,
    ticks: PlayerTicks<'a>,
    /// The main lane's output while the round runs, then everybody's.
    out: PlayerTicksOut,
}

impl<'a> RoundPhase for Players<'_, 'a> {
    type Lane = PlayerTicks<'a>;
    type Back = PlayerTicksOut;
    const KIND: PhaseKind = PhaseKind::Players;
    const EFFECTS: RoundEffects = RoundEffects::Kept;

    fn survival(&mut self) -> (&mut WorldSurvival, &Global) {
        (self.survival, self.ticks.global)
    }

    fn begin(&mut self, _: &Sequencer) {}

    fn lend(&self) -> PlayerTicks<'a> {
        self.ticks
    }

    fn run_main(
        &mut self,
        mobs: &mut WorldMobs,
        level: &mut Level,
        units: &[Unit],
        runner: &Runner,
    ) {
        let units = units.iter().map(|u| (u.position, u.root));
        self.survival.tick_player_units(
            level,
            &mut mobs.cx,
            &self.ticks,
            units,
            &mut self.out,
            Some(runner),
        );
    }

    fn run_lane(
        lane: PlayerTicks<'a>,
        parts: &mut LaneParts,
        units: &[Unit],
        runner: &Runner,
    ) -> Self::Back {
        let mut out = PlayerTicksOut::default();
        let units = units.iter().map(|u| (u.position, u.root));
        parts.survival.tick_player_units(
            &mut parts.level,
            &mut parts.mobs.cx,
            &lane,
            units,
            &mut out,
            Some(runner),
        );
        out
    }

    fn end(&mut self, backs: Vec<Self::Back>, _: &Sequencer) -> u32 {
        let main = std::mem::take(&mut self.out);
        self.out = PlayerTicksOut::merge(std::iter::once(main).chain(backs).collect());
        0
    }
}

impl WorldMobs {
    /// The walk over the units whose roots `roots` gives in walk order: each root's tick and
    /// its passengers' ([`soulshale_game::riding::TickWalk`]); after every unit its drops enter
    /// the world ([`WorldSurvival::settle`]), then `unit_end` runs. `ents` are the level's
    /// entities, taken out of it.
    pub(super) fn walk(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        ents: &mut Entities,
        mut roots: impl FnMut(&Entities) -> Option<EntityId>,
        mut unit_end: impl FnMut(&mut WorldMobs, &mut Level, &mut PhaseRun<'_>, &mut Entities),
    ) {
        let mut walk = std::mem::take(&mut self.ride_walk);
        while let Some(step) = walk.next_from(ents, &mut roots) {
            match step {
                Walk::Tick { id, .. } => {
                    let queued = self.cx.travel.len();
                    self.tick_one(level, run, ents, id);
                    let left = self.cx.travel.get(queued..).is_some_and(|new| {
                        new.iter().any(|r| {
                            matches!(r, soulshale_game::portal::TravelRequest::Portal { entity, .. } if *entity == id)
                        })
                    });
                    if left {
                        walk.left_world(id);
                    }
                }
                Walk::StopRiding(id) => stop_riding_in_walk(
                    level,
                    run.survival,
                    run.global,
                    run.dimension,
                    run.rules,
                    run.hooks,
                    ents,
                    id,
                ),
                Walk::UnitEnd => {
                    if run.survival.unsettled(level) {
                        std::mem::swap(&mut level.entities, ents);
                        run.survival.settle(level, run.global);
                        std::mem::swap(&mut level.entities, ents);
                    }
                    unit_end(self, level, run, ents);
                }
            }
        }
        self.ride_walk = walk;
    }

    /// The entity walk as a round of lanes: `false` (and nothing happened) unless rounds are
    /// on, the planner found enough units that may tick apart and tick helpers are free.
    pub(super) fn walk_in_lanes(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        compute: &Compute,
    ) -> bool {
        let helpers = compute.phase_threads().saturating_sub(1);
        if !self.lanes.enabled || helpers == 0 {
            return false;
        }
        self.lanes.escape_backoff = self.lanes.escape_backoff.saturating_sub(1);
        let started = soulshale_platform::time::now();
        let ran = self
            .plan_round(level, run.hooks, PhaseKind::Walk)
            .is_some_and(|plan| {
                self.round(
                    level,
                    &mut EntityWalk { run },
                    &plan,
                    compute,
                    helpers,
                    started,
                )
            });
        if !ran {
            self.lanes.idle(level);
        }
        ran
    }

    /// The players' ticks (`ServerPlayer.doTick`, [`WorldSurvival::do_tick`]): in a round of
    /// lanes when rounds are on, the planner found enough players that may tick apart and
    /// tick helpers are free, else on the world's thread.
    pub(crate) fn player_ticks(
        &mut self,
        level: &mut Level,
        survival: &mut WorldSurvival,
        global: &Global,
        dimension: &str,
        portals: &mut PortalRequests,
    ) {
        let compute = survival.compute.clone();
        if level.entities.no_players()
            || !compute.is_some_and(|c| {
                self.players_in_lanes(level, survival, global, dimension, portals, &c)
            })
        {
            let started = soulshale_platform::time::now();
            survival.do_tick(level, &mut self.cx, global, dimension, portals);
            if self.lanes.enabled {
                self.lanes.payoff[PhaseKind::Players as usize]
                    .serial(level.entities.player_count(), started.elapsed());
            }
        }
    }

    /// [`Self::player_ticks`] as a round: `false` (and nothing happened) when none runs.
    fn players_in_lanes(
        &mut self,
        level: &mut Level,
        survival: &mut WorldSurvival,
        global: &Global,
        dimension: &str,
        portals: &mut PortalRequests,
        compute: &Compute,
    ) -> bool {
        let helpers = compute.phase_threads().saturating_sub(1);
        if !self.lanes.enabled || helpers == 0 {
            return false;
        }
        let hooks = crate::plugins::Hooks::of(global, dimension);
        let started = soulshale_platform::time::now();
        let Some(plan) = self.plan_round(level, &hooks, PhaseKind::Players) else {
            return false;
        };
        let mut phase = Players {
            survival,
            ticks: PlayerTicks {
                global,
                dimension,
                after_portal: false,
                // The lanes tick their players' walks through the blocks themselves.
                ahead: &[],
            },
            out: PlayerTicksOut::default(),
        };
        if !self.round(level, &mut phase, &plan, compute, helpers, started) {
            return false;
        }
        let Players {
            survival, mut out, ..
        } = phase;
        *portals = std::mem::take(&mut out.portals);
        survival.finish_player_ticks(level, global, &mut out.removed);
        true
    }

    /// The plan of a round of `phase` this tick, or `None`: a test's forced split, else the
    /// planner's unless the world backs off after an escape or a plan without enough units,
    /// or a plugin that is not region-safe listens to an event of the rounds.
    fn plan_round(
        &mut self,
        level: &mut Level,
        hooks: &crate::plugins::Hooks<'_>,
        phase: PhaseKind,
    ) -> Option<Plan> {
        #[cfg(feature = "test-support")]
        let forced = FORCED.with(|f| {
            f.borrow()
                .as_deref()
                .map(|lanes| plan::forced(level, lanes))
        });
        #[cfg(not(feature = "test-support"))]
        let forced: Option<Plan> = None;
        // A forced plan replaces the planner and its backoff, not the plugins' rule.
        let plan = match forced {
            Some(plan) if hooks.host.region_safe() => match phase {
                PhaseKind::Walk => plan,
                PhaseKind::Players => plan.for_players(&level.entities, 0)?,
            },
            Some(_) => return None,
            None => {
                let backoff = &mut self.lanes.plan_backoff[phase as usize];
                if *backoff > 0 {
                    *backoff -= 1;
                    return None;
                }
                if self.lanes.escape_backoff > 0 || !hooks.host.region_safe() {
                    return None;
                }
                let found = match phase {
                    PhaseKind::Walk => plan::plan(level, self.cx.settings, self.lanes.min_units),
                    PhaseKind::Players => plan::plan(level, self.cx.settings, 0)
                        .and_then(|p| p.for_players(&level.entities, self.lanes.min_players)),
                };
                let Some(plan) = found else {
                    self.lanes.plan_backoff[phase as usize] = PLAN_BACKOFF;
                    return None;
                };
                plan
            }
        };
        Some(plan)
    }

    /// Runs a round of `phase` over `plan`: the level, mob state and survival state go to
    /// the lanes, every runner runs its units, and everything comes back with every output in
    /// walk order. `false` (and nothing happened) when no tick helper is free or the entities
    /// cannot be split. A round slower than the phase serially (from `started`, the start of
    /// its planning) stops the phase's rounds for [`PLAN_BACKOFF`] ticks.
    fn round<P: RoundPhase>(
        &mut self,
        level: &mut Level,
        phase: &mut P,
        plan: &Plan,
        compute: &Compute,
        helpers: usize,
        started: Instant,
    ) -> bool {
        // A round lends cell partitions of the entities.
        if !level.entities.is_partitioned() {
            level.entities.set_partitioned(true);
            self.lanes.partitioned = true;
        }
        let back: Mutex<Vec<(usize, LaneParts, P::Back)>> = Mutex::new(Vec::new());
        let (plugin_escapes, on_escape) = plugin_escapes();
        let round = compute.scope(|scope| {
            let gang = scope.gang(plan.wanted(helpers));
            if gang.threads() == 0 {
                return None;
            }
            let split = plan.split(gang.threads());
            let all: usize = split.units.iter().map(Vec::len).sum();
            let units = (all, all - split.units.first().map_or(0, Vec::len));
            let firsts: Vec<u64> = split
                .units
                .iter()
                .map(|units| units.first().map_or(DONE, |u| u.position))
                .collect();
            let sequencer = Sequencer::new(&firsts);
            let levels = level.begin_lanes(&split.lanes, &sequencer)?;
            let lanes = levels.len();
            self.cx.begin_round(lanes, &sequencer);
            self.activation.begin_round(&sequencer);
            phase.survival().0.begin_round(P::EFFECTS);
            phase.begin(&sequencer);
            let settings = streams::hand_in(&sequencer);
            let counts = units;
            let mut units = split.units.into_iter();
            let main_units = units.next().unwrap_or_default();
            let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> = Vec::with_capacity(lanes);
            for (index, (lane_level, units)) in levels.into_iter().zip(units).enumerate() {
                let mobs = self.lend(index + 1, |id| lane_level.entities.store.has_row(id));
                let mut parts = LaneParts {
                    level: lane_level,
                    mobs,
                    survival: phase.survival().0.lend(),
                };
                let lane = phase.lend();
                let (sequencer, back) = (Arc::clone(&sequencer), &back);
                let on_escape = Arc::clone(&on_escape);
                jobs.push(Box::new(move || {
                    let own = streams::enter(settings);
                    let given = {
                        let runner = Runner::enter(&sequencer, index + 1);
                        let _plugins = RoundThread::enter(on_escape);
                        parts.level.prepare_lane();
                        P::run_lane(lane, &mut parts, &units, &runner)
                    };
                    streams::leave(own);
                    back.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((index, parts, given));
                }));
            }
            gang.spawn(jobs);
            {
                let runner = Runner::enter(&sequencer, 0);
                let _plugins = RoundThread::enter(on_escape);
                phase.run_main(self, level, &main_units, &runner);
            }
            Some((sequencer, counts))
        });
        let Some((sequencer, units)) = round else {
            return false;
        };
        let mut lanes = back.into_inner().unwrap_or_else(PoisonError::into_inner);
        lanes.sort_by_key(|(index, ..)| *index);
        let plugin_escapes = plugin_escapes.load(Ordering::Relaxed);
        self.end_round(level, phase, &sequencer, lanes, plugin_escapes, units);
        let kind = P::KIND as usize;
        if self.lanes.judge_payoff && !self.lanes.payoff[kind].paid(units.0, started.elapsed()) {
            self.lanes.plan_backoff[kind] = PLAN_BACKOFF;
        }
        true
    }

    /// One runner's units of the walk: the walk over them, each root only while it still
    /// holds its slot in the tick order (as the serial walk skips removed entities). After
    /// every unit the shared streams it took go back to the round and every output notes
    /// where it ends.
    fn run_units(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        units: &[Unit],
        runner: &Runner,
    ) {
        let mut ents = std::mem::take(&mut level.entities);
        let mut next = units.iter();
        let current = Cell::new(DONE);
        let roots = |ents: &Entities| {
            for unit in next.by_ref() {
                if ents.store.tick_slot(unit.root).map(u64::from) == Some(unit.position) {
                    runner.advance(unit.position);
                    current.set(unit.position);
                    return Some(unit.root);
                }
            }
            None
        };
        self.walk(level, run, &mut ents, roots, |mobs, level, run, ents| {
            let position = current.get();
            std::mem::swap(&mut level.entities, ents);
            level.give_back(runner);
            mobs.cx.give_back(runner);
            mobs.activation.give_back(runner);
            if let Some(tnt) = &mut run.tnt_left {
                tnt.give_back(runner);
            }
            streams::give_back(runner);
            level.mark_unit(position);
            run.survival.mark_unit(position);
            mobs.cx.mark_unit(position);
            std::mem::swap(&mut level.entities, ents);
        });
        level.entities = ents;
    }

    /// Ends a round of `phase` with `units` (all, and those in lanes): the lanes' states come
    /// back and their outputs join the main lane's in walk order; escapes (with the
    /// `plugin_escapes` of events for plugins that are not region-safe) are logged and stop
    /// rounds for a while.
    fn end_round<P: RoundPhase>(
        &mut self,
        level: &mut Level,
        phase: &mut P,
        sequencer: &Sequencer,
        lanes: Vec<(usize, LaneParts, P::Back)>,
        plugin_escapes: u32,
        units: (usize, usize),
    ) {
        let mut levels = Vec::with_capacity(lanes.len());
        let mut cxs = Vec::with_capacity(lanes.len());
        let mut survivals = Vec::with_capacity(lanes.len());
        let mut backs = Vec::with_capacity(lanes.len());
        for (_, parts, given) in lanes {
            let LaneParts {
                level: lane_level,
                mobs,
                survival,
            } = parts;
            levels.push(lane_level);
            survivals.push(survival);
            cxs.push(self.take_back(mobs));
            backs.push(given);
        }
        let (mut escapes, walk) = level.end_lanes(levels, sequencer);
        escapes += plugin_escapes;
        escapes += self.cx.end_round(cxs, sequencer);
        self.activation.end_round(sequencer);
        let (survival, global) = phase.survival();
        escapes += survival.end_round(survivals, walk, level, global);
        escapes += phase.end(backs, sequencer);
        streams::take_back(sequencer);
        let stats = &mut self.lanes.stats;
        let (all, apart) = (units.0 as u64, units.1 as u64);
        match P::KIND {
            PhaseKind::Walk => {
                stats.walk_rounds += 1;
                stats.walk_units += all;
                stats.walk_units_apart += apart;
            }
            PhaseKind::Players => {
                stats.player_rounds += 1;
                stats.players += all;
                stats.players_apart += apart;
            }
        }
        self.lanes.idle = 0;
        if escapes > 0 {
            self.lanes.stats.escapes += u64::from(escapes);
            self.lanes.escape_backoff = ESCAPE_BACKOFF;
            log::warn!(
                "An entity round reached beyond its lanes ({escapes} times); entities tick \
                 serially for {ESCAPE_BACKOFF} ticks"
            );
        }
    }

    /// The mob state of lane `index` of a round: the main lane's settings and a context of its
    /// own; `owns` tells the lane's entities.
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive list of the fields: what a lane gets of each"
    )]
    fn lend(&mut self, index: usize, owns: impl Fn(EntityId) -> bool) -> WorldMobs {
        // Every field, so that a new one needs a decision here. The spawners, spawn state and
        // custom spawners are the main lane's only: no entity tick uses them.
        let WorldMobs {
            fight: _,
            fight_data,
            cx,
            spawner: _,
            table,
            seed,
            settings,
            rule_settings,
            rule_spawn_intervals,
            relief,
            limits: _,
            plugin: _,
            spawn_intervals,
            speeds: _,
            generated: _,
            scratch: _,
            ticks,
            env_memo: _,
            activation,
            activation_players: _,
            bolt_hits: _,
            phantoms: _,
            patrols: _,
            cats: _,
            siege: _,
            raids_data,
            traders: _,
            trader_data,
            item_scratch: _,
            ride_walk: _,
            deferred_actions: _,
            profiling,
            scarce,
            entity_profile: _,
            lanes: _,
        } = self;
        WorldMobs {
            fight: None,
            fight_data: fight_data.clone(),
            cx: cx.lend(index, owns),
            spawner: soulshale_game::mob::spawn::Spawner::default(),
            table: table.clone(),
            seed: *seed,
            settings: *settings,
            rule_settings: *rule_settings,
            rule_spawn_intervals: *rule_spawn_intervals,
            relief: *relief,
            limits: soulshale_game::mob::spawn::SpawnLimits::default(),
            plugin: super::plugin_spawns::PluginSpawns::default(),
            spawn_intervals: *spawn_intervals,
            speeds: crate::spawn_speed::PlayerSpeeds::default(),
            generated: Vec::new(),
            scratch: Vec::new(),
            ticks: *ticks,
            env_memo: None,
            activation: activation.lend(),
            activation_players: Vec::new(),
            bolt_hits: Vec::new(),
            phantoms: soulshale_game::mob::fam::undead::phantom::PhantomSpawner::default(),
            patrols: soulshale_game::mob::fam::illager::patrol::PatrolSpawner::default(),
            cats: soulshale_game::mob::spawn::CatSpawner::default(),
            siege: soulshale_game::raid::siege::VillageSiege::default(),
            raids_data: raids_data.clone(),
            traders: None,
            trader_data: trader_data.clone(),
            item_scratch: crate::blocks::ItemScratch::default(),
            ride_walk: soulshale_game::riding::TickWalk::default(),
            deferred_actions: 0,
            profiling: *profiling,
            scarce: *scarce,
            entity_profile: None,
            lanes: Lanes::lend(),
        }
    }

    /// Takes a lane's mob state apart: its context for [`MobContext::end_round`], its counts
    /// into this state's.
    fn take_back(&mut self, lane: WorldMobs) -> MobContext {
        self.deferred_actions += lane.deferred_actions;
        lane.cx
    }
}

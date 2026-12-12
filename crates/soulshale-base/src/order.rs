//! Walk order across parallel lanes: the shared streams of a world that entity ticks running in
//! lanes must still use in the serial order.
//!
//! A *round* ticks a world's entities in *runners*: threads that each run their own units (one
//! entity's tick each) in the walk order of the serial phase, all at the same time. A unit is
//! named by its *position* in the serial walk. A few things are shared by every runner and give
//! the serial result only when they are used in walk order: the level random, the sound seeds,
//! the entity seed stream, the network ids and the scheduled-tick counter. A unit that uses one
//! of them first takes the *turn* ([`turn`]): it waits until every unit before it in the walk
//! has finished. It keeps the turn until it ends, because it may draw again later in its tick.
//!
//! The streams live in the round's [`Sequencer`] while the round runs. A runner's copy of a
//! stream holds a *marker* ([`marker`]) instead of a state; the first use of the copy takes the
//! turn and the stream's state ([`claim`]); the runner gives it back when the unit ends
//! ([`Runner::give_back`]). The serial walk never sees a marker, so outside a round all of this
//! is one never-taken branch.
//!
//! **No deadlock.** A runner waits only for units at lower positions. The runner whose next unit
//! has the lowest position never waits, and every runner of a round runs at the same time, so
//! the walk always moves on. Waiting parks the thread; nothing spins.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use crate::random::LegacyRandom;

/// A shared stream of a world: state that units must use in walk order. Most are randoms
/// (a [`LegacyRandom`] with a [`marker`]); [`Stream::SubTick`] is a counter
/// ([`COUNTER_MARKER`]); the others are states of their own type ([`Ordered`],
/// [`claim_state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stream {
    /// The level random (`level.getRandom()`).
    Level = 0,
    /// The sound seeds (`soundSeedGenerator`).
    SoundSeeds = 1,
    /// The seeds of new entities and shuffled lists (unique seeds and the parity stream).
    EntitySeeds = 2,
    /// The random of entities that is not the level random (orbs and players).
    EntityRandom = 3,
    /// The random of insecure UUIDs (Vanilla's `RandomSource.create()` per UUID).
    Uuids = 4,
    /// The random of sound seeds outside the level's generator (items players use).
    SoundSource = 5,
    /// The scheduled-tick sub-order counter (`nextSubTickCount`).
    SubTick = 6,
    /// The counters of block entities (ids, ticker slots, the change sequence).
    BlockEntityCounters = 7,
    /// The range of brain sensors' targeting conditions, carried from mob to mob.
    SensorRange = 8,
    /// The path nodes left this tick when they are limited.
    PathBudget = 9,
    /// The wake-up budgets of the activation range.
    Activation = 10,
    /// What `max-tnt-per-tick` still allows this tick.
    TntLeft = 11,
}

impl Stream {
    /// Every stream.
    pub const ALL: [Stream; 12] = [
        Stream::Level,
        Stream::SoundSeeds,
        Stream::EntitySeeds,
        Stream::EntityRandom,
        Stream::Uuids,
        Stream::SoundSource,
        Stream::SubTick,
        Stream::BlockEntityCounters,
        Stream::SensorRange,
        Stream::PathBudget,
        Stream::Activation,
        Stream::TntLeft,
    ];

    fn index(self) -> usize {
        usize::from(self as u8)
    }

    fn from_index(index: i64) -> Option<Stream> {
        Stream::ALL
            .into_iter()
            .find(|s| i64::from(*s as u8) == index)
    }
}

/// The state of a stream while the round holds it.
type Held = Option<Box<dyn Any + Send>>;

/// The bit a marker state carries: a legacy random's state has 48 bits, so no real state has
/// it.
const MARKER_BIT: i64 = 1 << 62;

/// The marker state of `stream`: a runner's copy of the stream while it does not hold it.
#[must_use]
pub const fn marker(stream: Stream) -> i64 {
    MARKER_BIT | stream as i64
}

/// The position of a runner that has no unit left.
pub const DONE: u64 = u64::MAX;

/// Most runners of a round (the waiting mask has one bit per runner).
pub const MAX_RUNNERS: usize = 64;

/// One runner's place in the round.
#[derive(Debug)]
#[repr(align(128))]
struct Place {
    /// The position of the unit the runner runs or runs next; [`DONE`] when it has none.
    next: AtomicU64,
    /// Set when the runner may stop parking.
    wake: Mutex<bool>,
    signal: Condvar,
}

/// The order of one round: the runners' positions and the shared streams while the round runs.
#[derive(Debug)]
pub struct Sequencer {
    places: Box<[Place]>,
    /// One bit per runner parked in [`Sequencer::wait_turn`].
    waiting: AtomicU64,
    /// The streams' states that no unit holds.
    held: Mutex<[Held; Stream::ALL.len()]>,
}

impl Sequencer {
    /// A round of `firsts.len()` runners (at most [`MAX_RUNNERS`]) whose first units are at
    /// `firsts` ([`DONE`] for a runner without units).
    #[must_use]
    pub fn new(firsts: &[u64]) -> Arc<Sequencer> {
        assert!(
            firsts.len() <= MAX_RUNNERS,
            "a round has at most {MAX_RUNNERS} runners"
        );
        Arc::new(Sequencer {
            places: firsts
                .iter()
                .map(|&first| Place {
                    next: AtomicU64::new(first),
                    wake: Mutex::new(false),
                    signal: Condvar::new(),
                })
                .collect(),
            waiting: AtomicU64::new(0),
            held: Mutex::new(std::array::from_fn(|_| None)),
        })
    }

    /// Hands the world's state of `stream` to the round (before the runners start): a
    /// [`LegacyRandom`], an `i64` counter, or the stream's own type.
    pub fn put<T: Any + Send>(&self, stream: Stream, state: T) {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)[stream.index()] =
            Some(Box::new(state));
    }

    /// The state of `stream` after the round, if it was handed in as a `T`.
    #[must_use]
    pub fn take<T: Any + Send>(&self, stream: Stream) -> Option<T> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner)[stream.index()].take();
        held.and_then(|b| b.downcast::<T>().ok()).map(|b| *b)
    }

    /// The state of `stream` at the end of the round, when every runner has given it back.
    #[must_use]
    #[allow(
        clippy::panic,
        reason = "a broken invariant of the round: a runner kept the stream or it was never \
                  handed in"
    )]
    pub fn finish<T: Any + Send>(&self, stream: Stream) -> T {
        match self.take(stream) {
            Some(state) => state,
            None => panic!("{stream:?} did not come back from the round"),
        }
    }

    /// Whether runner `me` at position `at` is first: every other runner is further on.
    fn is_first(&self, me: usize, at: u64) -> bool {
        self.places
            .iter()
            .enumerate()
            .all(|(i, p)| i == me || p.next.load(Ordering::SeqCst) > at)
    }

    /// Parks runner `me` until its unit is first in the walk.
    fn wait_turn(&self, me: usize) {
        let Some(place) = self.places.get(me) else {
            return;
        };
        let at = place.next.load(Ordering::SeqCst);
        if self.is_first(me, at) {
            return;
        }
        let bit = 1u64 << me;
        loop {
            self.waiting.fetch_or(bit, Ordering::SeqCst);
            if self.is_first(me, at) {
                self.waiting.fetch_and(!bit, Ordering::SeqCst);
                return;
            }
            let mut wake = place.wake.lock().unwrap_or_else(PoisonError::into_inner);
            while !*wake {
                wake = place
                    .signal
                    .wait(wake)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            *wake = false;
        }
    }

    /// Runner `me` moves on to the unit at `next` ([`DONE`]: it has none left), and wakes the
    /// parked runner whose turn it now is.
    fn advance(&self, me: usize, next: u64) {
        let Some(place) = self.places.get(me) else {
            return;
        };
        place.next.store(next, Ordering::SeqCst);
        let mut waiting = self.waiting.load(Ordering::SeqCst);
        while waiting != 0 {
            let other = waiting.trailing_zeros() as usize;
            waiting &= waiting - 1;
            let Some(theirs) = self.places.get(other) else {
                continue;
            };
            if self.is_first(other, theirs.next.load(Ordering::SeqCst)) {
                self.waiting.fetch_and(!(1u64 << other), Ordering::SeqCst);
                *theirs.wake.lock().unwrap_or_else(PoisonError::into_inner) = true;
                theirs.signal.notify_one();
            }
        }
    }

    #[allow(
        clippy::panic,
        reason = "a broken invariant of the round: the stream was not handed in or given back"
    )]
    fn claim<T: Any + Send>(&self, me: usize, stream: Stream) -> T {
        self.wait_turn(me);
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner)[stream.index()].take();
        match held.map(<Box<dyn Any + Send>>::downcast::<T>) {
            Some(Ok(state)) => *state,
            Some(Err(_)) => panic!("{stream:?} holds another type"),
            None => panic!("{stream:?} was not handed to the round or not given back"),
        }
    }

    #[allow(
        clippy::panic,
        reason = "a broken invariant of the round: the stream was not handed in or given back"
    )]
    fn peek<T: Any + Send + Clone>(&self, me: usize, stream: Stream) -> T {
        self.wait_turn(me);
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        match held[stream.index()].as_ref().map(|b| b.downcast_ref::<T>()) {
            Some(Some(state)) => state.clone(),
            Some(None) => panic!("{stream:?} holds another type"),
            None => panic!("{stream:?} was not handed to the round or not given back"),
        }
    }

    fn give_back<T: Any + Send>(&self, stream: Stream, state: T) {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)[stream.index()] =
            Some(Box::new(state));
    }
}

/// The runner of the current thread.
struct Current {
    sequencer: Arc<Sequencer>,
    me: usize,
}

thread_local! {
    /// The round runner on this thread; `None` outside a round (the serial walk).
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
    /// The shake seed of this thread's runners ([`set_shake`]).
    static SHAKE: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Test mode: a runner on this thread pauses a pseudo-random 0–255 µs (by `seed` and the
/// position) whenever it moves on to a unit, so that tests see many interleavings of the
/// runners. `None` (the default) turns it off.
pub fn set_shake(seed: Option<u64>) {
    SHAKE.set(seed);
}

/// The pause of [`set_shake`] before the unit at `position`.
fn shake(position: u64) {
    if let Some(seed) = SHAKE.get() {
        let mixed = (seed ^ position).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        soulshale_platform::thread::sleep(std::time::Duration::from_micros(mixed >> 56));
    }
}

/// The current thread's part in a round: it runs runner `me`'s units. Dropping it ends the
/// runner's part ([`DONE`]).
#[derive(Debug)]
pub struct Runner {
    sequencer: Arc<Sequencer>,
    me: usize,
}

impl Runner {
    /// Makes the current thread runner `me` of `sequencer` until the returned value drops.
    #[must_use]
    pub fn enter(sequencer: &Arc<Sequencer>, me: usize) -> Runner {
        CURRENT.with_borrow_mut(|current| {
            debug_assert!(current.is_none(), "a thread runs one runner at a time");
            *current = Some(Current {
                sequencer: Arc::clone(sequencer),
                me,
            });
        });
        Runner {
            sequencer: Arc::clone(sequencer),
            me,
        }
    }

    /// The unit that ran ends; the runner's next unit is at `next` ([`DONE`]: none). Give the
    /// streams back ([`Runner::give_back`]) first.
    pub fn advance(&self, next: u64) {
        shake(next);
        self.sequencer.advance(self.me, next);
    }

    /// If `random` holds its stream's state (the unit claimed it), hands it back to the round
    /// and leaves the marker of `stream` in its place.
    pub fn give_back(&self, stream: Stream, random: &mut LegacyRandom) {
        if random.is_marker() {
            return;
        }
        let state = std::mem::replace(random, LegacyRandom::marked(stream));
        self.sequencer.give_back(stream, state);
    }

    /// If `value` holds the counter of `stream` (the unit claimed it), hands it back to the
    /// round and leaves [`COUNTER_MARKER`] in its place.
    pub fn give_back_counter(&self, stream: Stream, value: &mut i64) {
        if *value == COUNTER_MARKER {
            return;
        }
        let held = std::mem::replace(value, COUNTER_MARKER);
        self.sequencer.give_back(stream, held);
    }

    /// Hands the state of `stream` the unit claimed ([`claim_state`]) back to the round.
    pub fn give_back_state<T: Any + Send>(&self, stream: Stream, state: T) {
        self.sequencer.give_back(stream, state);
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.sequencer.advance(self.me, DONE);
        CURRENT.with_borrow_mut(|current| *current = None);
    }
}

/// Whether escapes panic where they happen (`SOULSHALE_LANE_STRICT` set): to find what a
/// failing test's escape was.
static STRICT: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("SOULSHALE_LANE_STRICT").is_some());

/// An *escape* of a lane round: a runner reached what it does not hold (`what`). The caller
/// counts it; with `SOULSHALE_LANE_STRICT` set it panics here, with `what` and the stack.
#[cold]
#[inline(never)]
#[allow(
    clippy::panic,
    reason = "a diagnosis mode for tests, never on in a server"
)]
pub fn escape(what: &str) {
    assert!(!*STRICT, "lane escape: {what}");
}

/// The escapes among `checks` (what, whether it escaped), each reported to [`escape`].
#[must_use]
pub fn escapes(checks: &[(&str, bool)]) -> u32 {
    let mut n = 0;
    for &(what, escaped) in checks {
        if escaped {
            escape(what);
            n += 1;
        }
    }
    n
}

/// The value a runner's copy of a counter holds while it does not hold the counter.
pub const COUNTER_MARKER: i64 = i64::MIN;

/// Whether the current thread runs a unit of a round.
#[must_use]
pub fn in_round() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

/// Takes the turn for the running unit if the thread runs one: waits until every unit before
/// it in the walk has finished. A no-op outside a round. Call it before using a shared
/// counter that has no marker of its own (the network ids).
pub fn turn() {
    CURRENT.with_borrow(|current| {
        if let Some(c) = current {
            c.sequencer.wait_turn(c.me);
        }
    });
}

/// The state of the stream whose marker is `marker`, for the running unit: takes the turn,
/// then the state. Only a runner's copy of a stream holds a marker, so outside a round this
/// is a broken invariant.
#[must_use]
#[allow(
    clippy::panic,
    reason = "a marker outside a round is a broken invariant, never input"
)]
pub fn claim(marker: i64) -> LegacyRandom {
    let stream = Stream::from_index(marker & !MARKER_BIT)
        .unwrap_or_else(|| panic!("{marker:#x} is no stream marker"));
    CURRENT.with_borrow(|current| match current {
        Some(c) => c.sequencer.claim(c.me, stream),
        None => panic!("the marker of {stream:?} was drawn from outside a round"),
    })
}

/// The value of the counter of `stream` for the running unit: takes the turn, then the
/// value. Call it when a copy of the counter holds [`COUNTER_MARKER`].
#[must_use]
pub fn claim_counter(stream: Stream) -> i64 {
    claim_state(stream)
}

/// The state of `stream` (of its own type `T`) for the running unit: takes the turn, then the
/// state. Only a runner without the state calls it, so outside a round this is a broken
/// invariant.
#[must_use]
#[allow(
    clippy::panic,
    reason = "a claim outside a round is a broken invariant, never input"
)]
pub fn claim_state<T: Any + Send>(stream: Stream) -> T {
    CURRENT.with_borrow(|current| match current {
        Some(c) => c.sequencer.claim(c.me, stream),
        None => panic!("{stream:?} was claimed outside a round"),
    })
}

/// A copy of the state of `stream` for the running unit, which reads it without changing it:
/// takes the turn, then copies the state the round holds.
#[must_use]
#[allow(
    clippy::panic,
    reason = "a peek outside a round is a broken invariant, never input"
)]
pub fn peek_state<T: Any + Send + Clone>(stream: Stream) -> T {
    CURRENT.with_borrow(|current| match current {
        Some(c) => c.sequencer.peek(c.me, stream),
        None => panic!("{stream:?} was read outside a round"),
    })
}

/// A state that units of a round must use in walk order, carried by stream `S`
/// (`Stream::X as u8`): outside a round it is a plain value; in a round, every runner's copy
/// is empty until a unit uses it, which takes the turn and the state ([`claim_state`]), and
/// the runner gives it back when the unit ends ([`Ordered::give_back`]). Outside a round all
/// of this is one never-taken branch.
#[derive(Clone, Debug)]
pub struct Ordered<T, const S: u8> {
    /// The state while this copy holds it.
    value: Option<T>,
}

impl<T: Default, const S: u8> Default for Ordered<T, S> {
    fn default() -> Self {
        Ordered {
            value: Some(T::default()),
        }
    }
}

impl<T: Any + Send + Clone, const S: u8> Ordered<T, S> {
    /// The stream that carries the state.
    fn stream() -> Stream {
        Stream::from_index(i64::from(S)).unwrap_or(Stream::Level)
    }

    /// A state of its own.
    pub const fn new(value: T) -> Self {
        Ordered { value: Some(value) }
    }

    /// The state, to change it: taken from the round in walk order if this copy does not
    /// hold it.
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        if self.value.is_none() {
            self.claim();
        }
        match &mut self.value {
            Some(value) => value,
            None => unreachable_state(Self::stream()),
        }
    }

    /// A copy of the state, to read it: from the round in walk order if this copy does not
    /// hold it.
    #[inline]
    #[must_use]
    pub fn get(&self) -> T {
        match &self.value {
            Some(value) => value.clone(),
            None => peek_state(Self::stream()),
        }
    }

    /// Replaces the state.
    #[inline]
    pub fn set(&mut self, value: T) {
        *self.get_mut() = value;
    }

    #[cold]
    #[inline(never)]
    fn claim(&mut self) {
        self.value = Some(claim_state(Self::stream()));
    }

    /// Starts a round: the state goes to `sequencer`, this copy holds nothing.
    pub fn hand_in(&mut self, sequencer: &Sequencer) {
        if let Some(value) = self.value.take() {
            sequencer.put(Self::stream(), value);
        }
    }

    /// A runner's copy for the round: it holds nothing.
    #[must_use]
    pub fn lane_copy(&self) -> Self {
        Ordered { value: None }
    }

    /// After every unit of a round: hands the state back to the round if the unit took it.
    pub fn give_back(&mut self, runner: &Runner) {
        if let Some(value) = self.value.take() {
            runner.give_back_state(Self::stream(), value);
        }
    }

    /// Ends the round: the state comes back from `sequencer`.
    pub fn finish(&mut self, sequencer: &Sequencer) {
        self.value = Some(sequencer.finish(Self::stream()));
    }
}

/// A copy that holds no state was used outside the round that took it.
#[cold]
#[allow(
    clippy::panic,
    reason = "a broken invariant of the round: the state was neither held nor claimed"
)]
fn unreachable_state(stream: Stream) -> ! {
    panic!("{stream:?} is neither held nor in a round")
}

/// Where the entries of each unit end in one runner's copy of an output list (effects, sounds,
/// block changes): what [`merge_runs`] needs to put the entries of all runners into walk
/// order. Mark the list after every unit ([`Runs::mark`]).
#[derive(Clone, Debug, Default)]
pub struct Runs {
    /// Per unit that added entries: its position and the list's length after it.
    ends: Vec<(u64, usize)>,
}

impl Runs {
    /// The unit at `position` ended with the list `len` long.
    #[inline]
    pub fn mark(&mut self, position: u64, len: usize) {
        if len > self.ends.last().map_or(0, |&(_, end)| end) {
            self.ends.push((position, len));
        }
    }

    /// Whether no unit added entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Forgets all units.
    pub fn clear(&mut self) {
        self.ends.clear();
    }
}

/// One list in [`merge_runs`]: its entries, its runs left and where the next run starts.
type Cursor<'a, T> = (std::vec::IntoIter<T>, &'a [(u64, usize)], usize);

/// Appends the entries of every runner's list to `out` in walk order: the entries of the unit
/// at the lowest position first, each unit's in its own order. `lists` are the runners' lists
/// with their [`Runs`]; entries after a list's last mark (none should be) follow at the end.
pub fn merge_runs<T>(out: &mut Vec<T>, lists: Vec<(Vec<T>, &Runs)>) {
    let total: usize = lists.iter().map(|(l, _)| l.len()).sum();
    out.reserve(total);
    // Per list: its entries, its next run and where that run starts.
    let mut cursors: Vec<Cursor<'_, T>> = lists
        .into_iter()
        .map(|(list, runs)| (list.into_iter(), runs.ends.as_slice(), 0))
        .collect();
    loop {
        let next = cursors
            .iter()
            .enumerate()
            .filter_map(|(i, (_, runs, _))| runs.first().map(|&(p, _)| (p, i)))
            .min();
        let Some((_, i)) = next else {
            break;
        };
        let Some((list, runs, start)) = cursors.get_mut(i) else {
            break;
        };
        let Some((&(_, end), rest)) = runs.split_first() else {
            break;
        };
        out.extend(list.by_ref().take(end.saturating_sub(*start)));
        *start = end;
        *runs = rest;
    }
    for (list, _, _) in cursors {
        out.extend(list);
    }
}

/// [`merge_runs`] of lists that come with their own runs.
pub fn merge_runs_owned<T>(out: &mut Vec<T>, lists: Vec<(Vec<T>, Runs)>) {
    let (lists, runs): (Vec<_>, Vec<_>) = lists.into_iter().unzip();
    merge_runs(out, lists.into_iter().zip(&runs).collect());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::RandomSource;

    #[test]
    fn runs_merge_in_walk_order() {
        let mut a = Runs::default();
        let mut b = Runs::default();
        // Runner a: unit 1 adds two entries, unit 4 one; runner b: unit 2 one, unit 3 none,
        // unit 5 two.
        a.mark(1, 2);
        a.mark(4, 3);
        b.mark(2, 1);
        b.mark(3, 1);
        b.mark(5, 3);
        let mut out = vec!["before"];
        merge_runs(
            &mut out,
            vec![(vec!["1a", "1b", "4"], &a), (vec!["2", "5a", "5b"], &b)],
        );
        assert_eq!(out, ["before", "1a", "1b", "2", "4", "5a", "5b"]);
    }

    #[test]
    fn serial_draws_never_see_a_marker() {
        assert!(!in_round());
        let mut random = LegacyRandom::new(7);
        assert!(!random.is_marker());
        random.next_int();
    }

    /// Units spread over runners draw from the level random and the counter in walk order:
    /// the draws equal those of the serial walk, whatever the timing.
    #[test]
    fn runners_draw_in_walk_order() {
        const UNITS: u64 = 400;
        const RUNNERS: usize = 4;
        let mut serial = LegacyRandom::new(42);
        let expected: Vec<(u64, i32, i64)> = (0..UNITS)
            .filter(|p| p % 3 != 1)
            .enumerate()
            .zip(0i64..)
            .map(|((_, p), i)| (p, serial.next_int(), i))
            .collect();
        for round in 0..8u64 {
            // Unit `p` runs on runner `(p * 7 + round) % RUNNERS`; units with `p % 3 == 1`
            // draw nothing.
            let owner = |p: u64| usize::try_from((p * 7 + round) % RUNNERS as u64).unwrap_or(0);
            let units: Vec<Vec<u64>> = (0..RUNNERS)
                .map(|r| (0..UNITS).filter(|&p| owner(p) == r).collect())
                .collect();
            let firsts: Vec<u64> = units
                .iter()
                .map(|u| u.first().copied().unwrap_or(DONE))
                .collect();
            let sequencer = Sequencer::new(&firsts);
            sequencer.put(Stream::Level, LegacyRandom::new(42));
            sequencer.put(Stream::SubTick, 0i64);
            let draws = Mutex::new(Vec::new());
            std::thread::scope(|s| {
                for (r, mine) in units.iter().enumerate() {
                    let (sequencer, draws) = (&sequencer, &draws);
                    s.spawn(move || {
                        let runner = Runner::enter(sequencer, r);
                        let mut random = LegacyRandom::marked(Stream::Level);
                        let mut counter = COUNTER_MARKER;
                        for (i, &p) in mine.iter().enumerate() {
                            if p % 3 != 1 {
                                if p % 5 == 0 {
                                    std::thread::yield_now();
                                }
                                let value = random.next_int();
                                if counter == COUNTER_MARKER {
                                    counter = claim_counter(Stream::SubTick);
                                }
                                draws
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .push((p, value, counter));
                                counter += 1;
                            }
                            runner.give_back(Stream::Level, &mut random);
                            runner.give_back_counter(Stream::SubTick, &mut counter);
                            runner.advance(mine.get(i + 1).copied().unwrap_or(DONE));
                        }
                    });
                }
            });
            let mut draws = draws.into_inner().unwrap_or_else(PoisonError::into_inner);
            draws.sort_unstable();
            assert_eq!(draws, expected, "round {round}");
            assert_eq!(
                sequencer.take::<LegacyRandom>(Stream::Level),
                Some(serial.clone())
            );
            assert_eq!(
                sequencer.take::<i64>(Stream::SubTick),
                i64::try_from(expected.len()).ok()
            );
        }
    }
}

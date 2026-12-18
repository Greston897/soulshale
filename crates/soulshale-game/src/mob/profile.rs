//! Optional per-kind timing of selected parts of a mob tick. Brain details are nested.
//! These are wall-clock durations while profiling, not sampling or worker CPU time.
//!
//! A timer site takes a slot once (`measure!` keeps it in a static) and records into a dense
//! `slots × kinds` table: no hashing on the hot path. One call in [`SAMPLE_RATE`] is measured
//! and stands for [`SAMPLE_RATE`] calls, so the report stays the same while the timers cost a
//! fraction of every mob tick.

use std::panic::Location;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use soulshale_data::entity::EntityTypeId;
use soulshale_platform::time::Duration;

use super::Tick;

/// How many calls one measured sample stands for (`1` = every call, exact).
pub const SAMPLE_RATE: u32 = 8;

/// Entity type registry ids index the tables directly (Vanilla's registry is dense and far
/// below this; an id beyond it records into the last slot).
const KINDS: usize = 512;

/// A timed operation inside a mob's tick. Brain operations are nested in kind-specific AI;
/// unlisted work remains in the entity total.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum MobPart {
    Base,
    BaseFluids,
    BaseWall,
    BaseEffects,
    Activation,
    DespawnIdle,
    DespawnOutside,
    Targets,
    Goals,
    Navigation,
    CustomAi,
    BrainSensors,
    BrainStart,
    BrainTick,
    Controls,
    Travel,
    TravelEntities,
    TravelCollision,
    TravelSupport,
    BlockEffects,
    Push,
    Loot,
}

impl MobPart {
    /// Description of the timed call, not an estimate of all work of that kind.
    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "base tick (effects, fluids, damage)",
            Self::BaseFluids => "base / fluid detection",
            Self::BaseWall => "base / suffocation check",
            Self::BaseEffects => "base / status effects",
            Self::Activation => "activation decision (includes nearby player checks)",
            Self::DespawnIdle => "inactive or selectors-only / despawn check",
            Self::DespawnOutside => {
                "outside block-ticking range / despawn check (outside entity type total)"
            }
            Self::Targets => "target selector",
            Self::Goals => "goal selector",
            Self::Navigation => "navigation (includes synchronous path searches)",
            Self::CustomAi => "kind-specific AI (includes brain)",
            Self::BrainSensors => "brain sensors (inside kind-specific AI)",
            Self::BrainStart => "brain behavior start (inside kind-specific AI)",
            Self::BrainTick => "brain behavior tick (inside kind-specific AI)",
            Self::Controls => "move/look/jump controls",
            Self::Travel => "travel and block collision",
            Self::TravelEntities => "travel / solid entity collision lookup",
            Self::TravelCollision => "travel / block and entity collision solver",
            Self::TravelSupport => "travel / supporting block",
            Self::BlockEffects => "inside-block effects",
            Self::Push => "entity pushing",
            Self::Loot => "item pickup",
        }
    }
}

/// Source location of a timer, not a sampled instruction or proof of the expensive line.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct TimerSite {
    pub file: &'static str,
    pub line: u32,
}

/// What one timer site records into ([`MobParts`]).
#[derive(Clone, Copy)]
struct SiteInfo {
    part: MobPart,
    site: TimerSite,
}

/// The timer sites of the process, in slot order: one append per `measure!` call site, ever.
static SITES: Mutex<Vec<SiteInfo>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The slot of `(part, at)`, appending it when it is new. Not the hot path: `measure!`
/// caches its slot in a static.
fn slot_of(part: MobPart, at: TimerSite) -> u32 {
    let mut sites = lock(&SITES);
    if let Some(index) = sites.iter().position(|s| s.part == part && s.site == at) {
        return u32::try_from(index).unwrap_or(u32::MAX);
    }
    sites.push(SiteInfo { part, site: at });
    u32::try_from(sites.len() - 1).unwrap_or(u32::MAX)
}

/// Accumulated timings, retained only during a profile: `slot * KINDS + kind` → time and the
/// calls it stands for.
#[derive(Debug, Default)]
pub struct MobParts {
    by: Vec<(Duration, u64)>,
}

impl MobParts {
    /// Records a wall-clock operation at its instrumented call site (directly, not sampled).
    #[track_caller]
    pub fn record(&mut self, kind: EntityTypeId, part: MobPart, elapsed: Duration) {
        let at = Location::caller();
        let slot = slot_of(
            part,
            TimerSite {
                file: at.file(),
                line: at.line(),
            },
        );
        self.record_slot(slot, kind, elapsed, 1);
    }

    /// The rows of the report: kind, part, call site, time and the calls it stands for.
    pub fn rows(&self) -> impl Iterator<Item = (EntityTypeId, MobPart, TimerSite, Duration, u64)> {
        let sites: Vec<SiteInfo> = lock(&SITES).iter().copied().collect();
        let mut rows = Vec::new();
        for (slot, info) in sites.into_iter().enumerate() {
            let start = slot * KINDS;
            for kind in 0..KINDS {
                if let Some(cell) = self.by.get(start + kind) {
                    if cell.1 > 0 {
                        rows.push((
                            EntityTypeId(u16::try_from(kind).unwrap_or(u16::MAX)),
                            info.part,
                            info.site,
                            cell.0,
                            cell.1,
                        ));
                    }
                }
            }
        }
        rows.into_iter()
    }

    /// One measured sample: `elapsed` stands for `calls` calls at `slot`.
    fn record_slot(&mut self, slot: u32, kind: EntityTypeId, elapsed: Duration, calls: u64) {
        let index = slot as usize * KINDS + (kind.0 as usize).min(KINDS - 1);
        if self.by.len() <= index {
            self.by.resize(index + 1, (Duration::ZERO, 0));
        }
        let entry = &mut self.by[index];
        entry.0 += elapsed;
        entry.1 += calls;
    }
}

/// Times only the named call. No clocks or allocations when profiling is off; one call in
/// [`SAMPLE_RATE`] is measured and stands for [`SAMPLE_RATE`] ([`SAMPLE_RATE`] `1` measures
/// every call exactly). The slot and the sample counter live in a static per call site.
macro_rules! measure {
    ($t:expr, $part:expr, $f:expr) => {{
        static SLOT: ::std::sync::atomic::AtomicU32 = ::std::sync::atomic::AtomicU32::new(u32::MAX);
        static SEEN: ::std::sync::atomic::AtomicU32 = ::std::sync::atomic::AtomicU32::new(0);
        $crate::mob::profile::measure_site(
            $t,
            $part,
            &SLOT,
            &SEEN,
            ::std::panic::Location::caller(),
            $f,
        )
    }};
}
pub(crate) use measure;

/// The body of [`measure!`]: the call site's slot is cached in `slot`, its sample counter in
/// `seen`.
pub(crate) fn measure_site<R>(
    t: &mut Tick<'_, '_>,
    part: MobPart,
    slot: &AtomicU32,
    seen: &AtomicU32,
    at: &'static Location<'static>,
    f: impl FnOnce(&mut Tick<'_, '_>) -> R,
) -> R {
    if t.cx.profile_parts.is_none() {
        return f(t);
    }
    if !seen
        .fetch_add(1, Ordering::Relaxed)
        .is_multiple_of(SAMPLE_RATE)
    {
        return f(t);
    }
    let mut site = slot.load(Ordering::Relaxed);
    if site == u32::MAX {
        site = slot_of(
            part,
            TimerSite {
                file: at.file(),
                line: at.line(),
            },
        );
        slot.store(site, Ordering::Relaxed);
    }
    let kind = t.mob_ref().kind.type_id();
    let start = soulshale_platform::time::now();
    let result = f(t);
    let elapsed = start.elapsed();
    if let Some(profile) = t.cx.profile_parts.as_mut() {
        profile.record_slot(
            site,
            kind,
            elapsed.saturating_mul(SAMPLE_RATE),
            u64::from(SAMPLE_RATE),
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulates_selected_operations_by_kind() {
        let mut parts = MobParts::default();
        let kind = soulshale_data::entity::ids::RABBIT;
        for micros in [2, 3] {
            parts.record(kind, MobPart::Activation, Duration::from_micros(micros));
        }
        parts.record(kind, MobPart::DespawnIdle, Duration::from_micros(7));
        let rows: Vec<_> = parts.rows().collect();
        assert_eq!(rows.len(), 2);
        let activation = rows
            .iter()
            .find(|(_, part, _, _, _)| *part == MobPart::Activation)
            .unwrap();
        assert_eq!((activation.3, activation.4), (Duration::from_micros(5), 2));
        assert!(activation.2.file.ends_with("mob/profile.rs"));
        assert!(activation.2.line > 0);
    }

    #[test]
    fn the_macro_samples_one_call_in_eight() {
        static SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
        static SEEN: AtomicU32 = AtomicU32::new(0);
        // Eight invocations of one call site: one measured sample of eight calls.
        let mut parts = MobParts::default();
        for _ in 0..SAMPLE_RATE {
            if SEEN
                .fetch_add(1, Ordering::Relaxed)
                .is_multiple_of(SAMPLE_RATE)
            {
                let kind = soulshale_data::entity::ids::RABBIT;
                let site = SLOT.load(Ordering::Relaxed);
                let site = if site == u32::MAX {
                    let at = Location::caller();
                    let site = slot_of(
                        MobPart::Push,
                        TimerSite {
                            file: at.file(),
                            line: at.line(),
                        },
                    );
                    SLOT.store(site, Ordering::Relaxed);
                    site
                } else {
                    site
                };
                parts.record_slot(
                    site,
                    kind,
                    Duration::from_micros(3).saturating_mul(SAMPLE_RATE),
                    u64::from(SAMPLE_RATE),
                );
            }
        }
        let rows: Vec<_> = parts.rows().collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].4, u64::from(SAMPLE_RATE));
    }
}

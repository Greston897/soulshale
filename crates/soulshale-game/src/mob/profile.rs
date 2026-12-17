//! Optional per-kind timing of selected parts of a mob tick. Brain details are nested.
//! These are wall-clock durations while profiling, not sampling or worker CPU time.

use soulshale_base::hash::FxHashMap;
use soulshale_data::entity::EntityTypeId;
use soulshale_platform::time::Duration;

use super::Tick;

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

/// Accumulated timings, retained only during a profile.
#[derive(Debug, Default)]
pub struct MobParts {
    /// Mob type and operation to elapsed time and calls.
    pub by: FxHashMap<(EntityTypeId, MobPart, TimerSite), (Duration, u64)>,
}

impl MobParts {
    /// Records a wall-clock operation at its instrumented call site.
    #[track_caller]
    pub fn record(&mut self, kind: EntityTypeId, part: MobPart, elapsed: Duration) {
        let at = std::panic::Location::caller();
        self.record_at(
            kind,
            part,
            elapsed,
            TimerSite {
                file: at.file(),
                line: at.line(),
            },
        );
    }

    fn record_at(&mut self, kind: EntityTypeId, part: MobPart, elapsed: Duration, site: TimerSite) {
        let entry = self.by.entry((kind, part, site)).or_default();
        entry.0 += elapsed;
        entry.1 += 1;
    }
}

/// Times only the named call. No clocks or allocations when profiling is off.
#[inline]
#[track_caller]
pub(crate) fn measure<R>(
    t: &mut Tick<'_, '_>,
    part: MobPart,
    f: impl FnOnce(&mut Tick<'_, '_>) -> R,
) -> R {
    if t.cx.profile_parts.is_none() {
        return f(t);
    }
    let kind = t.mob_ref().kind.type_id();
    let start = soulshale_platform::time::now();
    let result = f(t);
    let elapsed = start.elapsed();
    if let Some(profile) = t.cx.profile_parts.as_mut() {
        let at = std::panic::Location::caller();
        profile.record_at(
            kind,
            part,
            elapsed,
            TimerSite {
                file: at.file(),
                line: at.line(),
            },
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
        let activation = parts
            .by
            .iter()
            .find(|((_, part, _), _)| *part == MobPart::Activation)
            .unwrap();
        assert_eq!(*activation.1, (Duration::from_micros(5), 2));
        assert!(activation.0.2.file.ends_with("mob/profile.rs"));
        assert!(activation.0.2.line > 0);
        assert_eq!(parts.by.len(), 2);
    }
}

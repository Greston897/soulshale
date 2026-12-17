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
    Targets,
    Goals,
    Navigation,
    CustomAi,
    BrainSensors,
    BrainStart,
    BrainTick,
    Controls,
    Travel,
    BlockEffects,
    Push,
    Loot,
}

impl MobPart {
    /// Description of the timed call, not an estimate of all work of that kind.
    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "base tick (effects, fluids, damage)",
            Self::Targets => "target selector",
            Self::Goals => "goal selector",
            Self::Navigation => "navigation (includes synchronous path searches)",
            Self::CustomAi => "kind-specific AI (includes brain)",
            Self::BrainSensors => "brain sensors (inside kind-specific AI)",
            Self::BrainStart => "brain behavior start (inside kind-specific AI)",
            Self::BrainTick => "brain behavior tick (inside kind-specific AI)",
            Self::Controls => "move/look/jump controls",
            Self::Travel => "travel and block collision",
            Self::BlockEffects => "inside-block effects",
            Self::Push => "entity pushing",
            Self::Loot => "item pickup",
        }
    }
}

/// Accumulated timings, retained only during a profile.
#[derive(Debug, Default)]
pub struct MobParts {
    /// Mob type and operation to elapsed time and calls.
    pub by: FxHashMap<(EntityTypeId, MobPart), (Duration, u64)>,
}

/// Times only the named call. No clocks or allocations when profiling is off.
#[inline]
pub(crate) fn measure<R>(t: &mut Tick<'_, '_>, part: MobPart, f: impl FnOnce(&mut Tick<'_, '_>) -> R) -> R {
    if t.cx.profile_parts.is_none() {
        return f(t);
    }
    let kind = t.mob_ref().kind.type_id();
    let start = soulshale_platform::time::now();
    let result = f(t);
    let elapsed = start.elapsed();
    if let Some(profile) = t.cx.profile_parts.as_mut() {
        let entry = profile.by.entry((kind, part)).or_default();
        entry.0 += elapsed;
        entry.1 += 1;
    }
    result
}

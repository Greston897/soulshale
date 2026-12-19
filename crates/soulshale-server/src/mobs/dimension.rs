//! SPDX-License-Identifier: Apache-2.0
//! The dimension facts a world tick reads from the global state.

use crate::global::Global;

/// `getOverworldClockTime`: the ticks of the overworld clock.
pub(crate) fn overworld_clock_time(global: &Global) -> i64 {
    global
        .world
        .level
        .clocks()
        .clocks
        .iter()
        .find(|c| c.id == "minecraft:overworld")
        .map_or(0, |c| c.total_ticks)
}

/// The facts of a loaded world's dimension type (Vanilla's by key when it is not loaded).
pub(crate) fn dimension_facts(global: &Global, dimension: &str) -> crate::level::DimensionFacts {
    global
        .world
        .dimensions
        .world(dimension)
        .and_then(|w| global.world.dimensions.facts(w))
        .unwrap_or_else(|| crate::dimensions::facts_of(None, dimension))
}

/// `ServerLevel.getMoonBrightness`: dimensions with the `minecraft:moon` timeline follow it, the
/// others keep the attribute's default (`MoonPhase.FULL_MOON`).
pub(crate) fn moon_brightness(global: &Global, dimension: &str) -> f32 {
    /// `DimensionType.MOON_BRIGHTNESS_PER_PHASE`.
    const MOON_BRIGHTNESS: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];
    if !dimension_facts(global, dimension).timelines.moon {
        return 1.0;
    }
    let moon = {
        let clocks = global.world.level.clocks();
        clocks.timeline("minecraft:moon").and_then(|t| {
            clocks
                .clocks
                .get(t.clock)
                .map(|c| t.current_ticks(c.total_ticks))
        })
    }
    .unwrap_or(0);
    let phase = usize::try_from((moon / 24000).rem_euclid(8)).unwrap_or(0);
    MOON_BRIGHTNESS.get(phase).copied().unwrap_or(1.0)
}

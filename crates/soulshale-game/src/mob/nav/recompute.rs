//! Paths that a block change or a stuck navigation makes the mobs compute again
//! (`recomputePath`, `ServerLevel.sendBlockUpdated` for the navigating mobs).

use soulshale_base::{BlockPos, Vec3};

use super::{Path, Tick, Want, can_update_path, create_path_to_here};

/// `recomputePath`.
pub(super) fn recompute_path(t: &mut Tick<'_, '_>) {
    let time = t.game_time();
    if time - t.mob_ref().nav.time_last_recompute <= 20 || !can_update_path(t) {
        t.mob().nav.has_delayed_recomputation = true;
        return;
    }
    let Some(target) = t.mob_ref().nav.target_pos else {
        return;
    };
    let reach = t.mob_ref().nav.reach_range;
    t.mob().nav.path = None;
    let path = create_path_to_here(t, target, reach, Want::Inline).path();
    set_path(t, path);
    let nav = &mut t.mob().nav;
    nav.time_last_recompute = time;
    nav.has_delayed_recomputation = false;
}

/// Gives the mob `path`; a mob with a path counts for [`block_shape_changed`].
fn set_path(t: &mut Tick<'_, '_>, path: Option<Path>) {
    let some = path.is_some();
    t.mob().nav.path = path;
    if some {
        t.ents.note_pathing(t.id);
    }
}

/// `ServerLevel.sendBlockUpdated` for the navigating mobs after the collision shape at `pos`
/// changed: every mob whose remaining path passes near it (`shouldRecomputePath`) recomputes
/// its path (`recomputePath`): at once if its last computation is more than 20 ticks ago,
/// else on its next navigation tick. Each mob only changes its own path, so the order does
/// not matter, and a mob only reacts within its path, which lies within its reach: a lane
/// visits the mobs it holds.
pub fn block_shape_changed(level: &mut crate::level::Level, pos: BlockPos) {
    let mut due: Vec<soulshale_world::entity::EntityId> = Vec::new();
    let mut gone: Vec<soulshale_world::entity::EntityId> = Vec::new();
    {
        let ents = &level.entities;
        // Only mobs following a path can react. A mob whose path is gone or done leaves the
        // set: a done path stays done (it only advances or is cut), and a new one notes the
        // mob again.
        for id in ents.held_pathing() {
            let Some(nav) = ents.mob(id).map(|m| &m.nav) else {
                gone.push(id);
                continue;
            };
            let Some(path) = nav.path.as_ref().filter(|p| !p.is_done()) else {
                gone.push(id);
                continue;
            };
            if nav.has_delayed_recomputation {
                continue;
            }
            let Some(end) = path.nodes.last() else {
                continue;
            };
            let Some(p) = ents.store.get(id).map(|e| e.pos()) else {
                continue;
            };
            let middle = Vec3::new(
                (f64::from(end.x) + p.x) / 2.0,
                (f64::from(end.y) + p.y) / 2.0,
                (f64::from(end.z) + p.z) / 2.0,
            );
            let distance = (path.nodes.len() - path.next) as f64;
            let dx = f64::from(pos.x) + 0.5 - middle.x;
            let dy = f64::from(pos.y) + 0.5 - middle.y;
            let dz = f64::from(pos.z) + 0.5 - middle.z;
            if dx * dx + dy * dy + dz * dz < distance * distance {
                due.push(id);
            }
        }
    }
    if !gone.is_empty() {
        level.entities.forget_pathing(&gone);
    }
    if due.is_empty() {
        return;
    }
    // The order of Vanilla's `navigatingMobs` sweep: partition by partition, by mob row.
    due.sort_unstable_by_key(|&id| {
        level
            .entities
            .store
            .loc(id)
            .map_or((u32::MAX, u32::MAX), |l| (l.part, l.kind_row))
    });
    let time = level.game_time();
    // `recomputePath` within 20 ticks of the last one only marks it delayed.
    due.retain(|&id| {
        let Some(m) = level.entities.mob_mut(id) else {
            return false;
        };
        if time - m.nav.time_last_recompute > 20 {
            return m.nav.target_pos.is_some();
        }
        m.nav.has_delayed_recomputation = true;
        false
    });
    if due.is_empty() {
        return;
    }
    crate::level::mob_env::with_mob_env(level, |level, ents, env, cx| {
        cx.path_budget.set(u64::MAX);
        for id in due {
            let mut t = Tick {
                level,
                ents: &mut *ents,
                env: &mut *env,
                cx: &mut *cx,
                id,
            };
            let Some(target) = t.mob_ref().nav.target_pos else {
                continue;
            };
            let reach = t.mob_ref().nav.reach_range;
            t.mob().nav.path = None;
            let path = create_path_to_here(&mut t, target, reach, Want::Inline).path();
            set_path(&mut t, path);
            let nav = &mut t.mob().nav;
            nav.time_last_recompute = time;
            nav.has_delayed_recomputation = false;
        }
    });
}

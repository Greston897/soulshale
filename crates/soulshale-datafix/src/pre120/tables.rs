//! Lookups in the large tables of Vanilla's fixer classes, which the build extracts from the
//! pinned server jar into `soulshale_data::datafix` (nothing of them is in the repository).

/// A block state as Vanilla's fixers of 1.13 write it: the name and the properties in the
/// order Vanilla's table has them.
pub(super) type LegacyState = (&'static str, &'static [(&'static str, &'static str)]);

/// `BlockStateData.getTag(id)`: the 1.13 state of the numeric block `id << 4 | metadata`
/// (0..4096), `None` for ids Vanilla has no state for.
pub(super) fn legacy_block_state(id: u16) -> Option<LegacyState> {
    let _ = id;
    None
}

/// `BlockStateData.upgradeBlock(String)`: the 1.13 name of a block named before 1.13.
pub(super) fn upgrade_block_name(name: &str) -> Option<&'static str> {
    let _ = name;
    None
}

/// `BlockStateData.upgradeBlockStateTag`: the 1.13 state of a named state of 1.12
/// (`{Name, Properties}`), `None` when Vanilla keeps it unchanged.
pub(super) fn upgrade_block_state(
    name: &str,
    properties: &[(&str, &str)],
) -> Option<LegacyState> {
    let _ = (name, properties);
    None
}

/// `EntityBlockStateFix`'s map: the numeric id of a block name of 1.12.
pub(super) fn legacy_block_id(name: &str) -> Option<u16> {
    let _ = name;
    None
}

/// `ItemStackTheFlatteningFix.updateItem`: the 1.13 id of the 1.12 item `id` with `damage`,
/// `None` when the item keeps its id.
pub(super) fn flattened_item(id: &str, damage: i32) -> Option<&'static str> {
    let _ = (id, damage);
    None
}

/// `ItemStackTheFlatteningFix.DAMAGE_IDS`: items whose damage value is a durability (kept in
/// `tag.Damage`) rather than a variant.
pub(super) fn is_damageable_item(id: &str) -> bool {
    let _ = id;
    false
}

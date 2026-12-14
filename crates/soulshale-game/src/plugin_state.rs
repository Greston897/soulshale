//! Entity state that plugins set through the Paper and Bukkit API and Vanilla does not have.
//! Only entities that have any keep an entry, so a world without plugins pays nothing. The mob
//! states plugins write through Vanilla's own fields are [`crate::mob::fam::plugin_state`].

pub mod entity;
pub mod extra;
pub mod more;

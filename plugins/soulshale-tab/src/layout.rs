//! The layout (TAB's `layout`): fixed slots at the top of the player list, `columns` by `rows`
//! entries, each with the text of its template. A slot is a fake entry of the plugin (its UUID
//! is no player's), listed above the players, so the slots keep their place while players join
//! and leave; the players fill the rest of the list. Each viewer gets the slots' texts it does
//! not have yet, so a slot is only sent again when its text changed.

use soulshale_plugin::abi::{self, client::TabEntry};
use soulshale_plugin::{Result, Text, Uuid, raw};

use crate::config::Layout;
use crate::placeholder::{self, Snap};

/// The UUIDs of the slots start here; no player has such a UUID.
const SLOT_BASE: u128 = 0x534C_4159_0000_0000_0000_0000_0000_0000;
/// The order of the first slot: above every player's order (the players are numbered below).
const SLOT_ORDER: i32 = 1_000_000;

/// The UUID of slot `index`.
fn slot_uuid(index: usize) -> Uuid {
    Uuid::from_u128(SLOT_BASE | u128::try_from(index).unwrap_or(0))
}

/// The text of every slot for a viewer, as `MiniMessage`; a slot without a template is empty.
pub(crate) fn texts(layout: &Layout, snap: &Snap<'_>) -> Vec<String> {
    (0..usize::try_from(layout.capacity()).unwrap_or(0))
        .map(|index| {
            layout
                .slots
                .get(index)
                .map_or_else(String::new, |template| placeholder::resolve(snap, template))
        })
        .collect()
}

/// Sends the slots whose text differs from `shown` (what the viewer has) to the viewer.
pub(crate) fn show(viewer: Uuid, texts: &[String], shown: &[String]) -> Result<()> {
    for (index, text) in texts.iter().enumerate() {
        if shown.get(index) == Some(text) {
            continue;
        }
        let name = format!("slot{index:02}");
        let display = Text::mini(text);
        let entry = TabEntry {
            size: abi::size_of::<TabEntry>(),
            uuid: slot_uuid(index),
            name: abi::Str::new(&name),
            properties: abi::Str::new(""),
            flags: abi::client::tab_flag::LISTED,
            latency: 0,
            game_mode: abi::game_mode::SURVIVAL,
            display_name: display.raw(),
            order: SLOT_ORDER - i32::try_from(index).unwrap_or(0),
        };
        raw::client::tab_entry(&entry, &[viewer])?;
    }
    Ok(())
}

/// Removes the first `count` slots from a viewer's list.
pub(crate) fn hide(viewer: Uuid, count: usize) {
    for index in 0..count {
        let _ = raw::client::tab_remove(slot_uuid(index), &[viewer]);
    }
}

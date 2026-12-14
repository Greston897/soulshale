//! Plugin handlers of a container click or drag that write the world through the lent level
//! ([`crate::hooks::LentMenu::level_mut`]): the click runs on the written world, never on a
//! copy from before the event, and no item is duplicated or lost.

use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_data::block::ids as blocks;
use soulshale_protocol::packets::play::serverbound::ContainerInput;

use super::ClickContext;
use super::container::{MenuKind, Storage};
use super::tests::{install_data, level_with, open, request, stack};
use crate::block::container::items_mut;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentMenu};
use crate::inventory::PlayerInventory;
use crate::level::{Level, update};

const CHEST: BlockPos = BlockPos::new(0, 0, 0);

/// A plugin that runs `write` on the lent level in the handler of `kind`, counting it as a
/// plugin write (as the server's write path does).
struct Writes(EventKind, fn(&mut Level));

impl GameHooks for Writes {
    fn wants(&self, kind: EventKind) -> bool {
        kind == self.0
    }

    fn event_lent(&self, _: HookWorld<'_>, _: &mut Event, _: u128, lent: &mut dyn LentMenu) {
        let level = lent.level_mut().expect("an open container lends its level");
        (self.1)(level);
        level.note_plugin_write();
    }
}

/// A chest at [`CHEST`] holding `items` in its first slots, opened by a new player.
fn open_chest(items: &[(&str, i32)]) -> (Level, PlayerInventory) {
    install_data();
    let mut level = level_with(CHEST, blocks::CHEST.default_state());
    if let Some(slots) = items_mut(&mut level, CHEST) {
        for (slot, &(name, n)) in slots.iter_mut().zip(items) {
            *slot = stack(name, n);
        }
    }
    let mut inv = PlayerInventory::default();
    open(
        &mut inv,
        &mut level,
        request(
            MenuKind::Generic { rows: 3 },
            Storage::Block(CHEST),
            CHEST,
            blocks::CHEST,
        ),
    );
    (level, inv)
}

/// The items of `name` in item entities around the chest.
fn dropped(level: &Level, name: &str) -> i32 {
    let item = stack(name, 1).item;
    let mut found = Vec::new();
    let around = Aabb::new(-8.0, -64.0, -8.0, 8.0, 16.0, 8.0);
    level
        .entities
        .store
        .for_each_in(&around, false, |id| found.push(id));
    found
        .into_iter()
        .filter_map(|id| level.entities.item(id))
        .filter(|d| d.stack.item == item)
        .map(|d| d.stack.count)
        .sum()
}

/// A click handler that removes the clicked chest (its contents drop once): the click is
/// skipped, as the menu is no longer valid, so nothing is taken out of the gone container.
#[test]
fn click_on_a_chest_its_handler_removed_is_skipped() {
    let installed = crate::menu::tests::install_data();
    let game_data: Option<&crate::player::play::GameData> = Some(&installed);
    let installed = crate::menu::tests::install_data();
    let data: Option<&crate::player::play::GameData> = Some(&installed);
    let (mut level, mut inv) = open_chest(&[("diamond", 10)]);
    let hooks = Writes(EventKind::InventoryClick, |level| {
        level.set_block(CHEST, blocks::AIR.default_state(), update::ALL);
    });
    let mut drops = Vec::new();
    super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
        let writes = view.level.plugin_writes();
        assert!(view.click_events(game_data, &hooks, 1, 0, 0, ContainerInput::Pickup));
        assert!(!view.still_valid_after(writes, None, &|_| true, &|_| true));
    });
    assert!(inv.menu.carried.is_empty());
    assert_eq!(dropped(&level, "diamond"), 10);
    // Without a write the menu stays valid and the click runs.
    let (mut level, mut inv) = open_chest(&[("diamond", 10)]);
    let hooks = Writes(EventKind::InventoryClick, |_| {});
    super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
        let writes = view.level.plugin_writes();
        assert!(view.click_events(game_data, &hooks, 1, 0, 0, ContainerInput::Pickup));
        assert!(view.still_valid_after(writes, None, &|_| true, &|_| true));
        let ctx = ClickContext { infinite: false };
        super::container::click(data, view, 0, 0, ContainerInput::Pickup, ctx, &mut drops);
        assert_eq!(view.menu.state.carried.count, 10);
    });
}

/// A click handler that changes the clicked slot: the click picks up what the handler put
/// there (the live slot), not the stack from before the event.
#[test]
fn click_runs_on_what_its_handler_wrote() {
    let installed = crate::menu::tests::install_data();
    let game_data: Option<&crate::player::play::GameData> = Some(&installed);
    let installed = crate::menu::tests::install_data();
    let data: Option<&crate::player::play::GameData> = Some(&installed);
    let (mut level, mut inv) = open_chest(&[("diamond", 10)]);
    let hooks = Writes(EventKind::InventoryClick, |level| {
        if let Some(slots) = items_mut(level, CHEST) {
            slots[0] = stack("emerald", 3);
        }
    });
    let mut drops = Vec::new();
    super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
        let writes = view.level.plugin_writes();
        assert!(view.click_events(game_data, &hooks, 1, 0, 0, ContainerInput::Pickup));
        assert!(view.still_valid_after(writes, None, &|_| true, &|_| true));
        let ctx = ClickContext { infinite: false };
        super::container::click(data, view, 0, 0, ContainerInput::Pickup, ctx, &mut drops);
        let carried = &view.menu.state.carried;
        assert_eq!((carried.item, carried.count), (stack("emerald", 1).item, 3));
    });
    assert!(items_mut(&mut level, CHEST).is_some_and(|s| s[0].is_empty()));
}

/// A drag whose handler fills one of its target slots: the drag skips it and the rest stays
/// on the cursor (no stack of the drag overwrites the handler's).
#[test]
fn drag_skips_a_slot_its_handler_filled() {
    let installed = crate::menu::tests::install_data();
    let data: Option<&crate::player::play::GameData> = Some(&installed);
    let game_data = data;
    let (mut level, mut inv) = open_chest(&[]);
    let hooks = Writes(EventKind::InventoryDrag, |level| {
        if let Some(slots) = items_mut(level, CHEST) {
            slots[0] = stack("dirt", 64);
        }
    });
    let mut drops = Vec::new();
    super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
        view.menu.state.carried = stack("stone", 4);
        let ctx = ClickContext { infinite: false };
        // Start an even split, add slots 0 and 1, end it.
        for (slot, button) in [(-999, 0), (0, 1), (1, 1), (-999, 2)] {
            let writes = view.level.plugin_writes();
            assert!(view.click_events(
                game_data,
                &hooks,
                1,
                slot,
                button,
                ContainerInput::QuickCraft
            ));
            assert!(view.still_valid_after(writes, None, &|_| true, &|_| true));
            super::container::click(
                data,
                view,
                slot,
                button,
                ContainerInput::QuickCraft,
                ctx,
                &mut drops,
            );
        }
        let carried = &view.menu.state.carried;
        assert_eq!((carried.item, carried.count), (stack("stone", 1).item, 2));
    });
    let slots = items_mut(&mut level, CHEST).expect("chest");
    assert_eq!((slots[0].item, slots[0].count), (stack("dirt", 1).item, 64));
    assert_eq!((slots[1].item, slots[1].count), (stack("stone", 1).item, 2));
}

/// The cursor that commands (`player.cursor`, `/clear`) and plugins read and write is the open
/// menu's carried stack (`containerMenu.getCarried()`), never the inventory menu's while a
/// container is open.
#[test]
fn cursor_is_the_open_menus_carried_stack() {
    let (_level, mut inv) = open_chest(&[]);
    inv.menu.carried = stack("stone", 1);
    if let Some(menu) = inv.container.as_deref_mut() {
        menu.state.carried = stack("emerald", 8);
    }
    assert_eq!(inv.carried().count, 8);
    *inv.carried_mut() = stack("emerald", 12);
    let open = inv.container.as_deref().map(|m| m.state.carried.count);
    assert_eq!(open, Some(12));
    assert_eq!(inv.menu.carried.count, 1);
    inv.container = None;
    assert_eq!(inv.carried().count, 1);
}

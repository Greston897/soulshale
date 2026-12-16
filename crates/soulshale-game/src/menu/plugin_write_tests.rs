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
    let game_data: Option<&soulshale_gamedata::GameData> = Some(&installed);
    let installed = crate::menu::tests::install_data();
    let data: Option<&soulshale_gamedata::GameData> = Some(&installed);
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
    let game_data: Option<&soulshale_gamedata::GameData> = Some(&installed);
    let installed = crate::menu::tests::install_data();
    let data: Option<&soulshale_gamedata::GameData> = Some(&installed);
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
    let data: Option<&soulshale_gamedata::GameData> = Some(&installed);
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

#[test]
fn live_player_and_transferable_storage_conserve_items() {
    use crate::block::spawner_tests::add_player;
    use soulshale_config::GameMode;
    use soulshale_protocol::text::Component;
    let (mut level, _) = open_chest(&[]);
    let one = add_player(&mut level, Vec3::default(), GameMode::Survival);
    let (_, p) = level.entities.despawn_player(one).expect("player");
    let ids = level.network_ids_arc().clone();
    let owner = level.entities.spawn_player(
        &ids,
        123,
        Vec3::default(),
        soulshale_world::entity::Rotation::default(),
        p,
    );
    let viewer = add_player(&mut level, Vec3::default(), GameMode::Survival);
    for ender in [false, true] {
        let inv = &mut level.entities.player_mut(owner).expect("owner").inventory;
        if ender {
            inv.ender_chest[0] = stack("diamond", 2);
        } else {
            inv.items[0] = stack("diamond", 2);
        }
        assert!(
            super::open_player_storage(
                &mut level,
                viewer,
                owner,
                ender,
                Component::text("storage")
            )
            .is_some()
        );
        assert_eq!(
            super::open_menu_item(&level, viewer, 0),
            Some(stack("diamond", 2))
        );
        super::with_open_menu(&mut level, viewer, |slots, _| {
            slots.set_item(None, 0, stack("stone", 1));
        });
        assert!(super::close_for(&mut level, viewer));
        let inv = &level.entities.player(owner).expect("owner").inventory;
        assert_eq!(
            if ender {
                &inv.ender_chest[0]
            } else {
                &inv.items[0]
            },
            &stack("stone", 1)
        );
    }
    for name in [
        "furnace",
        "blast_furnace",
        "smoker",
        "brewing_stand",
        "lectern",
        "crafter_3x3",
    ] {
        let kind = super::plugin_kind(&format!("minecraft:{name}")).expect("machine");
        let copy = super::SharedContainer::new(kind.container_slots());
        copy.set(0, stack("diamond", 1));
        for id in [viewer, owner] {
            assert!(
                super::open_shared(&mut level, id, kind, Component::text("copy"), &copy).is_some()
            );
            assert_eq!(
                super::open_menu_item(&level, id, 0),
                Some(stack("diamond", 1))
            );
            assert!(super::close_for(&mut level, id));
        }
    }
    shared_take(&mut level, viewer, owner);
    let (mut second, _) = open_chest(&[("emerald", 7)]);
    let identity = second.block_entity_identity(CHEST);
    let target = super::remote::Owner::Block(CHEST, None, [identity, None]);
    let (id, remote) = super::remote::open(
        &mut level,
        &mut second,
        0xABCD,
        target,
        17,
        "minecraft:generic_9x3",
        Component::text("remote"),
    )
    .expect("two lent worlds");
    let inv = &mut level.entities.player_mut(viewer).expect("viewer").inventory;
    let queue = inv
        .container
        .as_mut()
        .and_then(|menu| menu.remote.as_mut())
        .expect("pending window");
    queue.push(soulshale_protocol::sets::ServerboundPlay::ContainerClick(
        soulshale_protocol::packets::play::serverbound::ContainerClick {
            container_id: id,
            state_id: 0,
            slot: 0,
            button: 0,
            input: ContainerInput::Pickup,
            changed: Vec::new(),
            carried: soulshale_protocol::packets::play::serverbound::HashedStack { item: None },
        },
    ));
    assert!(remote.tick(&mut level, &mut second));
    assert_eq!(super::cursor(&level, viewer), Some(stack("emerald", 7)));
    assert!(items_mut(&mut second, CHEST).is_some_and(|s| s[0].is_empty()));
    second.set_block(CHEST, blocks::AIR.default_state(), update::ALL);
    second.set_block(CHEST, blocks::CHEST.default_state(), update::ALL);
    assert!(!remote.tick(&mut level, &mut second));
    remote.release(&mut second);
    assert!(super::open_container(&level, viewer).is_none());
    assert_eq!(
        level
            .entities
            .player(viewer)
            .expect("viewer")
            .inventory
            .items
            .iter()
            .map(|s| s.count)
            .sum::<i32>(),
        7
    );
}

fn shared_take(
    level: &mut Level,
    viewer: soulshale_world::entity::EntityId,
    owner: soulshale_world::entity::EntityId,
) {
    use soulshale_protocol::text::Component;
    let copy = super::SharedContainer::new(27);
    copy.set(0, stack("diamond", 3));
    let kind = MenuKind::Generic { rows: 3 };
    for id in [viewer, owner] {
        assert!(super::open_shared(level, id, kind, Component::text("copy"), &copy).is_some());
    }
    let mut players = level.entities.lend_players();
    let row = level.entities.player_row(owner).expect("owner");
    super::with_menu_owner(level, &mut players, row, |p, level| {
        let inv = &mut p.inventory;
        let pos = Vec3::default();
        let drops = &mut Vec::new();
        super::container::with_view(inv, level, pos, None, None, |view| {
            let click = |view: &mut super::container::ContainerView<'_>, drops: &mut Vec<_>| {
                super::container::click(
                    None,
                    view,
                    0,
                    0,
                    ContainerInput::Pickup,
                    ClickContext { infinite: false },
                    drops,
                );
            };
            copy.set(0, stack("gold_ingot", 2));
            click(view, drops);
            assert!(view.menu.state.carried.is_empty());
            click(view, drops);
            assert_eq!(view.menu.state.carried, stack("gold_ingot", 2));
        });
    });
    level.entities.restore_players(players);
    assert!(super::open_menu_item(level, viewer, 0).is_some_and(|s| s.is_empty()));
    for id in [viewer, owner] {
        assert!(super::close_for(level, id));
    }
    assert!(copy.get(0).is_some_and(|s| s.is_empty()));
}

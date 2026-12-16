//! `handlePlaceRecipe` with Paper's `PlayerRecipeBookClickEvent`.

use super::Connection;
use crate::player::play::PlayContext;

impl Connection {
    /// `handlePlaceRecipe`: a known recipe from the recipe book into the open crafting grid or
    /// furnace; a ghost recipe when items are missing.
    pub(super) fn place_recipe(
        &mut self,
        p: &soulshale_protocol::packets::play::serverbound::PlaceRecipe,
        play: &mut PlayContext<'_>,
    ) {
        use crate::menu::recipe_place as place;
        use crate::recipe::book::RecipeRef;
        let sink = self.sink.as_ref();
        let actor = play.actor;
        if actor.game_mode == soulshale_config::GameMode::Spectator {
            return;
        }
        let recipes = &play.data.recipes;
        let Some(entry) = recipes.book.entry(p.recipe) else {
            return;
        };
        if !play
            .recipe_book
            .as_deref()
            .is_some_and(|b| b.contains(&entry.id))
        {
            return;
        }
        let Some(use_max_items) = click_event(play, &entry.id, p.use_max_items) else {
            return;
        };
        let Some(placement) = recipes.placement(entry.recipe) else {
            log::debug!("A player tried to place impossible recipe {}", entry.id);
            return;
        };
        let creative = actor.game_mode == soulshale_config::GameMode::Creative;
        let open_id = play
            .inventory
            .container
            .as_ref()
            .map_or(0, |m| m.state.container_id);
        if open_id != p.container_id {
            return;
        }
        let ghost = if play.inventory.container.is_none() {
            let RecipeRef::Crafting(index) = entry.recipe else {
                return;
            };
            let input = crate::recipe::CraftingInput::of(2, 2, &play.inventory.craft);
            let matches = recipes.crafting_matches(index, &input);
            let grid = grid_of(2, 2, 1);
            let ghost = place::place(
                Some(play.data),
                &mut *play.inventory,
                &grid,
                &placement,
                matches,
                use_max_items,
                creative,
                play.drops,
            );
            play.inventory
                .craft_prepare_event(Some(play.data), play.hooks, play.actor.uuid);
            play.inventory.flush_result_updates(sink);
            ghost
        } else {
            let PlayContext {
                level,
                inventory,
                drops,
                xp,
                random,
                ..
            } = play;
            let Some(level) = level.level_mut() else {
                return;
            };
            let in_range = |pos| actor.within_block_range(pos, 4.0);
            if !crate::menu::container::still_valid(
                inventory,
                level,
                actor.entity,
                &in_range,
                &|b| actor.within_entity_range(b, 4.0),
            ) {
                log::debug!("A player interacted with an invalid menu");
                return;
            }
            crate::menu::container::with_view(
                inventory,
                level,
                actor.pos,
                xp.as_deref_mut(),
                random.as_deref_mut(),
                |view| {
                    crate::menu::container::plugin::locked(view, |view| {
                        let Some((grid, matches)) = container_grid(view, play.data, entry.recipe)
                        else {
                            return false;
                        };
                        let ghost = place::place(
                            Some(play.data),
                            view,
                            &grid,
                            &placement,
                            matches,
                            use_max_items,
                            creative,
                            drops,
                        );
                        view.flush_result_updates(sink);
                        ghost
                    })
                },
            )
            .unwrap_or(false)
        };
        if ghost && let Some(display) = recipes.book.display(Some(play.data), p.recipe) {
            sink.send(
                &soulshale_protocol::packets::play::clientbound::PlaceGhostRecipe {
                    container_id: p.container_id,
                    display,
                },
            );
        }
    }
}

/// Paper's `PlayerRecipeBookClickEvent`: whether as many as possible are placed (a handler may
/// change it); `None` when a handler cancelled it and nothing is placed.
fn click_event(
    play: &PlayContext<'_>,
    recipe: &impl std::fmt::Display,
    use_max_items: bool,
) -> Option<bool> {
    let kind = crate::hooks::EventKind::PlayerRecipeBookClick;
    let hook_world = play.hook_world();
    match crate::player::player_event(play.hooks, hook_world, kind, play.actor.uuid, |e| {
        e.key = recipe.to_string();
        e.flags = u32::from(use_max_items);
    }) {
        Some(e) if e.cancelled => None,
        Some(e) => Some(e.flags != 0),
        None => Some(use_max_items),
    }
}

/// A crafting grid of `w` × `h` slots from slot `first` on, the result in slot 0.
fn grid_of(w: usize, h: usize, first: usize) -> crate::menu::recipe_place::Grid {
    let input: Vec<usize> = (first..first.saturating_add(w.saturating_mul(h))).collect();
    let mut content = vec![0];
    content.extend_from_slice(&input);
    crate::menu::recipe_place::Grid {
        width: w,
        height: h,
        clear: input.clone(),
        account: input.clone(),
        input,
        clear_content: content,
        account_full: false,
        suppress: false,
        content_direct: true,
    }
}

pub(crate) fn container_grid(
    view: &crate::menu::container::ContainerView<'_>,
    data: &soulshale_gamedata::GameData,
    recipe: crate::recipe::book::RecipeRef,
) -> Option<(crate::menu::recipe_place::Grid, bool)> {
    use crate::menu::container::MenuKind;
    use crate::menu::recipe_place::Grid;
    use crate::recipe::book::RecipeRef;
    let recipes = &data.recipes;
    let (grid, matches) = match (view.menu.kind, recipe) {
        (MenuKind::Crafting, RecipeRef::Crafting(index)) => {
            let cells = view.menu.local.get(1..10).unwrap_or_default();
            let input = crate::recipe::CraftingInput::of(3, 3, cells);
            let mut grid = grid_of(3, 3, 1);
            grid.suppress = true;
            (grid, recipes.crafting_matches(index, &input))
        }
        (MenuKind::Furnace(_), RecipeRef::Cooking(index)) => {
            let matches = recipes
                .cooking
                .get(index)
                .is_some_and(|r| r.ingredient.test(crate::menu::MenuSlots::item(view, 0)));
            let grid = Grid {
                width: 1,
                height: 1,
                input: vec![0],
                clear: vec![0, 2],
                clear_content: vec![0, 2],
                account: vec![0, 1, 2],
                account_full: true,
                suppress: false,
                content_direct: false,
            };
            (grid, matches)
        }
        _ => return None,
    };
    Some((grid, matches))
}

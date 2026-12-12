//! Block breaking: dig progress, abort and destroying blocks.

use super::super::sink::PacketSink;
use super::{
    Digging, FAST_BREAK_GRACE_TICKS, LevelRandom, LevelReader, PlayContext,
    block_action_restricted, block_update, crack_state, destroy_progress, dig_events,
    drop_resources, events_ids, hand_index, held, is_double_plant, is_game_master_block, item_use,
    wear,
};
use crate::block::place;
use crate::item;
use crate::level::update;
use crate::player::world::events;
use crate::stats::{Stat, StatType};
use dig_events::spawn_protection_message;
use soulshale_base::BlockPos;
use soulshale_base::jcast;
use soulshale_data::block::{BlockKind, BlockState, flags as block_flags};
use soulshale_protocol::packets::play::serverbound::{DigAction, Hand};
use wear::break_event_stack;
use wear::equipment_broken;
use wear::item_break_event;
use wear::item_damage_event;

impl Digging {
    /// `ackBlockChangesUpTo`.
    pub(super) fn ack(&mut self, sequence: i32) {
        self.ack_up_to = self.ack_up_to.max(sequence);
    }

    /// Whether [`Self::tick`] has more to do than [`Self::tick_counters`]: a dig or a delayed
    /// break runs.
    pub fn is_digging(&self) -> bool {
        self.is_destroying || self.has_delayed_destroy
    }

    /// The counters of [`Self::tick`], all it does while [`Self::is_digging`] is false.
    pub fn tick_counters(&mut self) {
        self.game_ticks = self.game_ticks.wrapping_add(1);
        // `dropSpamThrottler.tick()`: one less per tick.
        self.drop_spam = self.drop_spam.saturating_sub(1).max(0);
    }

    /// `ServerPlayerGameMode.tick`.
    pub fn tick(&mut self, ctx: &mut PlayContext<'_>, sink: &dyn PacketSink) {
        self.tick_counters();
        if self.has_delayed_destroy {
            let pos = self.delayed_destroy_pos;
            let state = ctx.level.block(pos);
            if state.is_air() {
                self.has_delayed_destroy = false;
                self.dig_gone(pos);
            } else {
                // The ticks since the dig started.
                let ticks = self.game_ticks.wrapping_sub(self.delayed_tick_start);
                let progress = self.increment_progress(ctx, state, pos, ticks);
                if progress >= 1.0 {
                    self.has_delayed_destroy = false;
                    self.destroy_block(ctx, pos, sink);
                    self.dig_gone(pos);
                } else if self.fast_break_check
                    && self.game_ticks.wrapping_sub(self.delayed_deadline) > 0
                {
                    // Too fast: the client took the block as broken, it gets it back.
                    self.has_delayed_destroy = false;
                    ctx.level.destroy_progress(ctx.actor.network_id, pos, -1);
                    self.last_sent_state = -1;
                    block_update(sink, ctx.level, pos);
                }
            }
        } else if self.is_destroying
            && let Some(pos) = self.destroy_pos
        {
            let state = ctx.level.block(pos);
            if state.is_air() {
                ctx.level.destroy_progress(ctx.actor.network_id, pos, -1);
                self.last_sent_state = -1;
                self.is_destroying = false;
                self.dig_gone(pos);
            } else {
                let ticks = self.game_ticks.wrapping_sub(self.destroy_progress_start);
                let event = if ticks % 4 == 0 {
                    events::PARTICLES_AND_SOUND_BLOCK_DESTROY_PROGRESS
                } else {
                    events::PARTICLES_BLOCK_DESTROY_PROGRESS
                };
                let progress = self.increment_progress(ctx, state, pos, ticks);
                // Vanilla sends the dig particles and sound only up to the full progress: a
                // client that has not finished yet sees and hears nothing more.
                if (0.0..=1.0).contains(&progress) {
                    ctx.level
                        .level_event(None, event, pos, i32::from(self.destroy_direction));
                }
            }
        }
    }

    fn increment_progress(
        &mut self,
        ctx: &mut PlayContext<'_>,
        state: BlockState,
        pos: BlockPos,
        ticks: i32,
    ) -> f32 {
        #[allow(clippy::as_conversions, reason = "Java's primitive cast")]
        let factor = jcast::i2f(ticks.saturating_add(1));
        let progress = destroy_progress(ctx, state) * factor;
        let crack = crack_state(progress);
        if crack != self.last_sent_state {
            dig_events::progress(ctx, pos, progress);
            ctx.level.destroy_progress(ctx.actor.network_id, pos, crack);
            self.last_sent_state = crack;
        }
        progress
    }

    /// `handlePlayerAction` for the digging actions, then `ackBlockChangesUpTo`.
    pub fn handle_action(
        &mut self,
        ctx: &mut PlayContext<'_>,
        action: DigAction,
        pos: BlockPos,
        direction: u8,
        sequence: i32,
        sink: &dyn PacketSink,
    ) {
        self.handle_block_break_action(ctx, action, pos, direction, sink);
        self.ack(sequence.max(0));
    }

    fn handle_block_break_action(
        &mut self,
        ctx: &mut PlayContext<'_>,
        action: DigAction,
        pos: BlockPos,
        direction: u8,
        sink: &dyn PacketSink,
    ) {
        if !ctx.actor.within_block_range(pos, 1.0) {
            if self.is_destroying && action == DigAction::AbortDestroyBlock {
                self.abort(ctx, pos);
            }
            return;
        }
        if pos.y > ctx.level.max_y() {
            block_update(sink, ctx.level, pos);
            return;
        }
        match action {
            DigAction::StartDestroyBlock => {
                if (ctx.spawn_protected)(pos) {
                    spawn_protection_message(sink, pos);
                    return;
                }
                if !ctx.level.within_border(pos) {
                    block_update(sink, ctx.level, pos);
                    return;
                }
                if !ctx.level.is_loaded(pos) {
                    block_update(sink, ctx.level, pos);
                    return;
                }
                // Bukkit's `PlayerInteractEvent` `LEFT_CLICK_BLOCK`: a cancelled hit leaves
                // the block as it is and corrects the client.
                if ctx.hooks.wants(crate::hooks::EventKind::PlayerInteract)
                    && !ctx.hooks.player_interact(
                        ctx.hook_world(),
                        ctx.actor.uuid,
                        crate::hooks::codes::interact::LEFT_CLICK_BLOCK,
                        hand_index(Hand::MainHand),
                        held(ctx, Hand::MainHand),
                        Some((pos, u32::from(direction % 6), ctx.level.block(pos), None)),
                    )
                {
                    block_update(sink, ctx.level, pos);
                    return;
                }
                if ctx.actor.creative() {
                    self.destroy_and_ack(ctx, pos, sink);
                    return;
                }
                if block_action_restricted(ctx, pos) {
                    block_update(sink, ctx.level, pos);
                    return;
                }
                self.destroy_progress_start = self.game_ticks;
                let state = ctx.level.block(pos);
                let mut progress = 1.0;
                if !state.is_air() {
                    self.hit_block = Some((pos, state));
                    if let Some(player) = ctx.actor.entity
                        && let Some(level) = ctx.level.level_mut()
                    {
                        level.attack_block(pos, player);
                    }
                    progress = destroy_progress(ctx, state);
                    let Some(p) = dig_events::damage(ctx, pos, direction, progress) else {
                        block_update(sink, ctx.level, pos);
                        return;
                    };
                    progress = p;
                }
                if !state.is_air() && progress >= 1.0 {
                    self.destroy_and_ack(ctx, pos, sink);
                } else {
                    if self.is_destroying
                        && let Some(old) = self.destroy_pos
                    {
                        block_update(sink, ctx.level, old);
                    }
                    self.is_destroying = true;
                    self.destroy_pos = Some(pos);
                    self.destroy_direction = direction % 6;
                    let crack = crack_state(progress);
                    ctx.level.destroy_progress(ctx.actor.network_id, pos, crack);
                    self.last_sent_state = crack;
                }
            }
            DigAction::ChangeDestroyDirection => self.destroy_direction = direction % 6,
            DigAction::StopDestroyBlock => {
                // Fast-break check: only the dig of the last start can be finished. It need not
                // be running: after an abort the client goes on digging its last target without
                // a new start (`sameDestroyTarget` ignores the abort), so its time counts from
                // that start, like Vanilla's.
                if self.fast_break_check && Some(pos) != self.destroy_pos {
                    block_update(sink, ctx.level, pos);
                    return;
                }
                if Some(pos) == self.destroy_pos {
                    let ticks = self.game_ticks.wrapping_sub(self.destroy_progress_start);
                    let state = ctx.level.block(pos);
                    if !state.is_air() {
                        #[allow(clippy::as_conversions, reason = "Java's primitive cast")]
                        let factor = jcast::i2f(ticks.saturating_add(1));
                        let progress = destroy_progress(ctx, state) * factor;
                        // Vanilla accepts 70 % to allow for latency (fast-break check).
                        if progress >= 0.7 {
                            self.is_destroying = false;
                            ctx.level.destroy_progress(ctx.actor.network_id, pos, -1);
                            self.destroy_and_ack(ctx, pos, sink);
                            self.dig_gone(pos);
                            return;
                        }
                        if !self.has_delayed_destroy {
                            self.is_destroying = false;
                            self.has_delayed_destroy = true;
                            self.delayed_destroy_pos = pos;
                            self.delayed_tick_start = self.destroy_progress_start;
                            // Latency allowance: as long again as the dig took, plus a second.
                            self.delayed_deadline = self
                                .game_ticks
                                .wrapping_add(ticks.max(0))
                                .wrapping_add(FAST_BREAK_GRACE_TICKS);
                        } else if self.fast_break_check {
                            self.is_destroying = false;
                            ctx.level.destroy_progress(ctx.actor.network_id, pos, -1);
                            block_update(sink, ctx.level, pos);
                        }
                    }
                }
            }
            DigAction::AbortDestroyBlock => self.abort(ctx, pos),
            _ => {}
        }
    }

    /// Fast-break check: the block of the last start is gone, so its dig time counts from now.
    /// A block that appears there later needs its whole dig time again, also when the client
    /// goes on digging it without a new start.
    fn dig_gone(&mut self, pos: BlockPos) {
        if self.fast_break_check && !self.is_destroying && self.destroy_pos == Some(pos) {
            self.destroy_progress_start = self.game_ticks;
        }
    }

    fn abort(&mut self, ctx: &mut PlayContext<'_>, pos: BlockPos) {
        if self.is_destroying {
            dig_events::abort(ctx, self.destroy_pos.unwrap_or(pos));
        }
        self.is_destroying = false;
        if let Some(old) = self.destroy_pos
            && old != pos
        {
            ctx.level.destroy_progress(ctx.actor.network_id, old, -1);
        }
        ctx.level.destroy_progress(ctx.actor.network_id, pos, -1);
    }

    fn destroy_and_ack(&mut self, ctx: &mut PlayContext<'_>, pos: BlockPos, sink: &dyn PacketSink) {
        if !self.destroy_block(ctx, pos, sink) {
            block_update(sink, ctx.level, pos);
        }
    }

    /// `ServerPlayerGameMode.destroyBlock`.
    pub fn destroy_block(
        &mut self,
        ctx: &mut PlayContext<'_>,
        pos: BlockPos,
        sink: &dyn PacketSink,
    ) -> bool {
        let state = ctx.level.block(pos);
        let tool = ctx.inventory.selected_item().clone();
        if item::item_id(&tool) == soulshale_data::item::ids::DEBUG_STICK {
            // `DebugStickItem.canDestroyBlock`: selects the next property instead.
            item_use::debug_stick(ctx, pos, false, Hand::MainHand, sink);
            return false;
        }
        if ctx.actor.creative() && !ctx.data.tools.can_destroy_in_creative(&tool) {
            return false;
        }
        if is_game_master_block(state) && !(ctx.actor.creative() && ctx.actor.permission_level >= 2)
        {
            block_update(sink, ctx.level, pos);
            return false;
        }
        if block_action_restricted(ctx, pos) {
            return false;
        }
        if !ctx
            .hooks
            .block_break(ctx.hook_world(), ctx.actor.uuid, pos, state)
        {
            block_update(sink, ctx.level, pos);
            return false;
        }
        let state = player_will_destroy(ctx, pos, state, &tool);
        // `DoublePlantBlock.playerWillDestroy`: the broken half drops while the other half is
        // still there (the `location_check` of tall grass and large ferns); `playerDestroy`
        // then drops nothing.
        let double_plant = is_double_plant(state);
        if double_plant && !ctx.actor.creative() {
            drop_resources(ctx, state, pos, &tool, None, None);
        }
        will_destroy_effects(ctx, pos, state, &tool);
        // The block entity as `playerDestroy` sees it (captured before the removal).
        let entity = ctx
            .level
            .level_mut()
            .and_then(|l| l.block_entity(pos).cloned());
        let kept = ctx
            .level
            .level_mut()
            .and_then(|l| l.block_entities.kept_components(pos).cloned());
        if ctx.actor.creative()
            && let Some(entity) = &entity
            && let Some(level) = ctx.level.level_mut()
        {
            // `ShulkerBoxBlock.playerWillDestroy`: a creative player still gets a filled box.
            crate::block::container::creative_shulker_drop(level, pos, state, entity);
            // `BeehiveBlock.playerWillDestroy`: a hive with bees or honey drops as an item.
            if crate::block::beehive::is_beehive(state.block()) {
                crate::block::beehive::creative_drop(level, pos, state);
            }
        }
        ctx.level.game_event(
            events_ids().block_destroy,
            pos,
            ctx.actor.entity,
            Some(state),
        );
        // `removeBlock`: the fluid of a waterlogged block stays.
        let replacement = state.fluid_state().block_state();
        let changed = ctx.level.set_block(pos, replacement, update::ALL);
        // `Block.destroy`: a moving block takes an extended piston base behind it along.
        if changed
            && state.block() == soulshale_data::block::ids::MOVING_PISTON
            && let Some(level) = ctx.level.level_mut()
        {
            crate::block::piston::moving_destroyed(level, pos, state);
        }
        if ctx.actor.creative() {
            if changed {
                empty_drop_event(ctx, state, pos);
            }
            return true;
        }
        let correct = !state.has(block_flags::REQUIRES_CORRECT_TOOL)
            || ctx.data.tools.is_correct_for_drops(&tool, state);
        self.mine_block(ctx, state);
        if changed && !correct {
            empty_drop_event(ctx, state, pos);
        }
        if changed && correct {
            // `Block.playerDestroy`: the statistic, exhaustion, the drops.
            ctx.award_stat(Stat::of(StatType::Mined, state.block().0), 1);
            ctx.exhaust(
                crate::gameplay_events::exhaustion_reason::BLOCK_MINED,
                0.005,
            );
            if !double_plant {
                drop_resources(ctx, state, pos, &tool, entity.as_ref(), kept.as_ref());
            }
            player_destroy_blocks(ctx, pos, state, &tool, entity.as_ref());
        }
        true
    }

    /// `ItemStack.mineBlock`: tools count as used and lose durability.
    fn mine_block(&mut self, ctx: &mut PlayContext<'_>, state: BlockState) {
        let tool = ctx.inventory.selected_item();
        if !ctx.data.tools.is_tool(tool) {
            return;
        }
        let used = tool.item;
        // `ItemStack.mineBlock`: the tool's durability first, then the statistic.
        self.hurt_tool(ctx, state);
        ctx.award_stat(Stat::of(StatType::Used, used), 1);
    }

    /// `Item.mineBlock`: a tool loses `damage_per_block` durability (not on instant blocks).
    #[allow(
        clippy::unused_self,
        reason = "Vanilla instance method, kept as a method of its type like in Java"
    )]
    fn hurt_tool(&mut self, ctx: &mut PlayContext<'_>, state: BlockState) {
        let damage = {
            let tool = ctx.inventory.selected_item();
            // `ShearsItem.mineBlock` skips only `#fire`, `Item.mineBlock` instant blocks.
            let shears = item::item_id(tool) == soulshale_data::item::ids::SHEARS;
            if (shears && crate::block::is_fire(state))
                || (!shears && state.misc().destroy_speed == 0.0)
            {
                return;
            }
            ctx.data.tools.damage_per_block(tool)
        };
        let infinite = ctx.actor.creative();
        let amount = crate::durability::change(
            ctx.inventory.selected_item(),
            i32::try_from(damage).unwrap_or(i32::MAX),
            infinite,
            &mut LevelRandom(&mut *ctx.level),
        );
        let tool = ctx.inventory.selected_item().clone();
        let amount = item_damage_event(
            ctx,
            &tool,
            amount,
            i32::try_from(damage).unwrap_or(i32::MAX),
            infinite,
        );
        let Some(tool) = ctx.inventory.selected_item_mut() else {
            return;
        };
        if amount == 0 {
            return;
        }
        let new_damage = item::damage(tool).saturating_add(amount);
        let before = break_event_stack(ctx.hooks, tool);
        let broke = crate::advancements::view::apply_damage(
            ctx.advancements.as_deref_mut(),
            ctx.stats.as_deref_mut(),
            tool,
            new_damage,
        );
        if broke {
            item_break_event(ctx, before);
            equipment_broken(ctx, Hand::MainHand);
        }
    }
}

/// Paper's `BlockDropItemEvent` of a broken block that drops nothing (a creative player, a
/// tool not correct for drops): fired with no items, as Paper fires it after every break.
fn empty_drop_event(ctx: &mut PlayContext<'_>, state: BlockState, pos: BlockPos) {
    if ctx.hooks.wants(crate::hooks::EventKind::BlockDrop) {
        let mut none = Vec::new();
        let _ = crate::block::drops::block_drop_event(
            ctx.hooks,
            ctx.hook_world(),
            ctx.actor.uuid,
            pos,
            state,
            &mut none,
            0,
        );
    }
}

/// The `playerWillDestroy` hooks of the blocks that act before the break: creaking hearts,
/// tripwires, TNT and piston heads, decorated pots (the state they leave) and piglin guarding.
fn player_will_destroy(
    ctx: &mut PlayContext<'_>,
    pos: BlockPos,
    state: BlockState,
    tool: &item::ItemStack,
) -> BlockState {
    // `CreakingHeartBlock.playerWillDestroy`: the creaking dies by the player's attack.
    if state.block() == soulshale_data::block::ids::CREAKING_HEART
        && let Some(player) = ctx.actor.entity
        && let Some(level) = ctx.level.level_mut()
    {
        let prevents = ctx.actor.creative();
        crate::block::creaking_heart::player_will_destroy(level, pos, state, player, prevents);
    }
    // `TripWireBlock.playerWillDestroy`: shears in the main hand disarm the string first.
    if state.block() == soulshale_data::block::ids::TRIPWIRE
        && let Some(level) = ctx.level.level_mut()
    {
        let shears = !tool.is_empty() && tool.item == soulshale_data::item::ids::SHEARS.0;
        crate::block::tripwire::wire_player_will_destroy(
            level,
            pos,
            state,
            shears,
            ctx.actor.entity,
        );
    }
    // `TntBlock` / `PistonHeadBlock.playerWillDestroy`: unstable TNT primes, a creative
    // player's piston head takes the base along.
    if let Some(level) = ctx.level.level_mut() {
        crate::block::break_hooks::player_will_destroy(level, state, pos, ctx.actor.creative());
    }
    // `DecoratedPotBlock.playerWillDestroy`: a tool that breaks pots cracks it (unless
    // enchanted against it); the cracked pot then breaks into its sherds.
    let state = if state.block() == soulshale_data::block::ids::DECORATED_POT
        && ctx
            .data
            .item_in_tag(tool.item, "minecraft:breaks_decorated_pots")
        && !crate::block::break_hooks::has_enchantment_tag(
            tool,
            "minecraft:prevents_decorated_pot_shattering",
        ) {
        let cracked = soulshale_worldgen::behaviour::StateExt::set_flag(state, "cracked", true);
        ctx.level.set_block(
            pos,
            cracked,
            update::INVISIBLE | update::SKIP_BLOCK_ENTITY_SIDEEFFECTS,
        );
        cracked
    } else {
        state
    };
    // `Block.playerWillDestroy`: breaking a block guarded by piglins angers them.
    if crate::block::place::tags::GUARDED_BY_PIGLINS.has(state)
        && let Some(player) = ctx.actor.entity
        && let Some(level) = ctx.level.level_mut()
    {
        level.output().piglin_anger.push((player, false));
    }
    state
}

/// `playerWillDestroy`: the break particles, the other half of double blocks and the shulker
/// box loot.
fn will_destroy_effects(
    ctx: &mut PlayContext<'_>,
    pos: BlockPos,
    state: BlockState,
    tool: &item::ItemStack,
) {
    // `playerWillDestroy`: break particles and sound for everyone else, and the other half
    // of double blocks.
    ctx.level.level_event(
        Some(ctx.actor.network_id),
        events::PARTICLES_DESTROY_BLOCK,
        pos,
        i32::from(state.0),
    );
    // `DoorBlock.playerWillDestroy`: also without the correct tool for drops the lower
    // half goes without dropping (`preventDropFromBottomPart`).
    let door = matches!(
        state.block().info().kind,
        BlockKind::DoorBlock | BlockKind::WeatheringCopperDoorBlock
    );
    let prevents = ctx.actor.creative()
        || door
            && state.has(block_flags::REQUIRES_CORRECT_TOOL)
            && !ctx.data.tools.is_correct_for_drops(tool, state);
    let mut extra = Vec::new();
    place::destroy_extra(state, pos, &LevelReader(&*ctx.level), prevents, &mut extra);
    for (p, s) in extra {
        let old = ctx.level.block(p);
        if ctx
            .level
            .set_block(p, s, update::ALL | update::SUPPRESS_DROPS)
        {
            ctx.level.level_event(
                Some(ctx.actor.network_id),
                events::PARTICLES_DESTROY_BLOCK,
                p,
                i32::from(old.0),
            );
        }
    }
    // `ShulkerBoxBlock.playerWillDestroy`: the loot table is rolled for the player (in
    // creative by `isEmpty`, without the player).
    if crate::block::container::kind_of(state.block())
        == Some(crate::block::container::Kind::ShulkerBox)
        && let Some(level) = ctx.level.level_mut()
    {
        let player = if ctx.actor.creative() {
            None
        } else {
            ctx.actor.entity
        };
        crate::block::chest_loot::unpack(level, pos, player);
    }
}

/// The block specific `playerDestroy` after the drops: turtle eggs, ice and beehives.
fn player_destroy_blocks(
    ctx: &mut PlayContext<'_>,
    pos: BlockPos,
    state: BlockState,
    tool: &item::ItemStack,
    entity: Option<&crate::level::BlockEntity>,
) {
    // `TurtleEggBlock.playerDestroy`: one egg less (`decreaseEggs`).
    if state.block() == soulshale_data::block::ids::TURTLE_EGG
        && let Some(level) = ctx.level.level_mut()
    {
        crate::block::eggs::decrease_eggs(level, pos, state);
    }
    if let Some(level) = ctx.level.level_mut() {
        crate::block::break_hooks::ice_player_destroy(level, state, pos, tool);
    }
    if crate::block::beehive::is_beehive(state.block())
        && let Some(player) = ctx.actor.entity
        && let Some(level) = ctx.level.level_mut()
    {
        crate::block::beehive::player_destroy(level, pos, state, entity, player, tool);
    }
}

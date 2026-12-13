//! Packet order around the queued entity actions: the world runs attacks, interactions and
//! item uses after the tick's packets, while drops, menu clicks and other inventory packets
//! change the stacks at once. Such a packet after a queued action waits until the world ran
//! it, then the rest of the tick's packets are handled, as Vanilla handles each in order.

use soulshale_protocol::packets::play::serverbound::DigAction;
use soulshale_protocol::sets::ServerboundPlay;

use soulshale_protocol::Inbound;

use super::{ChatContext, Connection, EntityAction, Handled, PlayerState};
use crate::player::movement::Kick;
use crate::player::movement::MoveContext;
use crate::player::play::PlayContext;

/// How often the world runs the queued actions and the packets that waited for them in one
/// tick; what still waits then goes to the next tick (one player cannot make the world run
/// all players' actions without bound).
pub const RESUME_ROUNDS: usize = 4;

impl Connection {
    /// Handles the packets of `taken` in order ([`Connection::handle_packets`]).
    pub(super) fn handle_taken(
        &mut self,
        mut taken: Vec<Inbound>,
        disconnected: bool,
        state: &mut PlayerState,
        ctx: MoveContext<'_>,
        chat: ChatContext<'_>,
        play: &mut PlayContext<'_>,
    ) -> Handled {
        self.drop_poses.clear();
        let mut rest = None;
        let mut packets = taken.drain(..);
        while let Some(inbound) = packets.next() {
            if !disconnected && self.waits_for_actions(&inbound.packet) {
                rest = Some(
                    std::iter::once(inbound)
                        .chain(packets.by_ref())
                        .collect::<Vec<_>>(),
                );
                break;
            }
            if let Some(recorded) = &mut self.recorded {
                recorded.push(inbound.packet.clone());
            }
            play.actor.pos = state.body.pos;
            play.level.actor_moved(state.body.pos);
            play.actor.y_rot = state.body.y_rot;
            play.actor.x_rot = state.body.x_rot;
            play.actor.on_ground = state.body.on_ground;
            play.actor.sneaking = state.shift_key_down;
            let deferred = play.hooks.deferred_writes();
            let dropped = play.drops.len();
            if let Err(Kick(reason)) = self.handle(inbound.packet, state, ctx, chat, play) {
                return Handled::Kick(reason);
            }
            if play.drops.len() > dropped {
                let a = &play.actor;
                self.drop_poses.push((dropped, a.pos, a.y_rot, a.x_rot));
            }
            // A plugin deferred a change in this packet's events (it could not write while
            // the packets are handled): the next packets wait for it until the next tick, so
            // they do not act on what it changed (a cancelled click paid twice).
            if !disconnected && play.hooks.deferred_writes() != deferred {
                self.inbound.put_back(packets.by_ref());
                break;
            }
        }
        drop(packets);
        if let Some(rest) = rest {
            taken.extend(rest);
            self.waiting = true;
        }
        self.taken = taken;
        self.client_loaded_event(play);
        if disconnected {
            return Handled::Disconnected;
        }
        if self.sink.is_closed() {
            Handled::Disconnected
        } else if self.sink.reconfigure_requested() {
            Handled::Reconfigure
        } else {
            Handled::Ok
        }
    }

    /// The packets of this tick that waited for the queued entity actions, once the world ran
    /// them (Vanilla handles each packet in order: a bow released before a drop shoots first).
    /// Nothing waits: nothing happens.
    pub fn resume_packets(
        &mut self,
        state: &mut PlayerState,
        ctx: MoveContext<'_>,
        chat: ChatContext<'_>,
        play: &mut PlayContext<'_>,
    ) -> Handled {
        if !std::mem::take(&mut self.waiting) {
            return Handled::Ok;
        }
        let taken = std::mem::take(&mut self.taken);
        self.handle_taken(taken, false, state, ctx, chat, play)
    }

    /// Packets of this tick wait for the queued entity actions
    /// ([`Connection::resume_packets`]).
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Whether `packet` has to wait until the world ran the queued entity actions: it changes
    /// the inventory at once (drops, menus, picks, item uses), while a queued action still
    /// acts on the stacks as they were when its packet came.
    pub(super) fn waits_for_actions(&self, packet: &ServerboundPlay) -> bool {
        changes_inventory(packet) && self.entity_actions.iter().any(EntityAction::uses_inventory)
    }

    /// Packets that waited and were not handled in their tick (the world's rounds ran out)
    /// go back in front of the queue for the next tick.
    pub(super) fn put_back_waiting(&mut self) {
        if std::mem::take(&mut self.waiting) {
            self.inbound.put_back(self.taken.drain(..));
        }
    }
}

impl EntityAction {
    /// Whether the action reads or changes the player's stacks when the world runs it: a later
    /// packet of the tick that changes them at once waits for it
    /// ([`Connection::resume_packets`]).
    pub fn uses_inventory(&self) -> bool {
        !matches!(
            self,
            EntityAction::Punch
                | EntityAction::Spectate(_)
                | EntityAction::OpenVehicleInventory
                | EntityAction::BindToFence(_)
                | EntityAction::StopUsing { .. }
        )
    }
}

/// The packets whose handlers change the player's stacks at once: drops, the menus (clicks,
/// closing, recipes, trades, buttons, renames), creative slots, picks, books, bundles and
/// item uses (`SWAP_ITEM_WITH_OFFHAND` and `set_carried_item` are undone around the queued
/// actions instead, see [`super::HeldAt`]).
fn changes_inventory(packet: &ServerboundPlay) -> bool {
    match packet {
        ServerboundPlay::PlayerAction(p) => !matches!(
            p.action,
            DigAction::SwapItemWithOffhand | DigAction::ReleaseUseItem
        ),
        ServerboundPlay::ContainerClick(_)
        | ServerboundPlay::ContainerClose(_)
        | ServerboundPlay::ContainerButtonClick(_)
        | ServerboundPlay::ContainerSlotStateChanged(_)
        | ServerboundPlay::PlaceRecipe(_)
        | ServerboundPlay::SelectTrade(_)
        | ServerboundPlay::RenameItem(_)
        | ServerboundPlay::SetBeacon(_)
        | ServerboundPlay::SetCreativeModeSlot(_)
        | ServerboundPlay::PickItemFromBlock(_)
        | ServerboundPlay::EditBook(_)
        | ServerboundPlay::SelectBundleItem(_)
        | ServerboundPlay::UseItem(_)
        | ServerboundPlay::UseItemOn(_) => true,
        _ => false,
    }
}

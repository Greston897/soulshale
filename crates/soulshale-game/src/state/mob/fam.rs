use crate::item::ItemStack;
use crate::state::mob::MobContext;
use crate::state::survival::player::Env;
use crate::state::{Entities, Level};
use soulshale_protocol::packets::play::serverbound::Hand;
use soulshale_world::entity::EntityId;

/// A player using an item on a mob (`mobInteract`).
pub struct Interact<'a, 'e> {
    pub level: &'a Level,
    pub ents: &'a mut Entities,
    pub env: &'a mut Env<'e>,
    pub cx: &'a mut MobContext,
    pub player: EntityId,
    pub target: EntityId,
    pub hand: Hand,
    pub sneaking: bool,
    /// The held stack (a copy; change the player's inventory through the helpers in
    /// `animal.rs`).
    pub stack: &'a ItemStack,
}

/// The kind state of a family mob.
#[derive(Clone, Debug, Default)]
pub enum Ext {
    #[default]
    None,
    /// A classic kind with state of its own (creeper, sheep, chicken, enderman).
    Classic(classic::State),
    Undead(undead::State),
    Brainy(brainy::State),
    Mount(mount::State),
    /// Boxed: the records are large and most mobs are of other families.
    Illager(Box<illager::State>),
    Companion(Box<companion::State>),
    Wildlife(Box<wildlife::State>),
    /// Armor stands and mannequins.
    Decor(Box<crate::state::decoration::stand::State>),
    Village(Box<village::State>),
}

/// A goal of a family.
#[derive(Clone, Copy, Debug)]
pub enum FamGoal {
    Undead(undead::Goal),
    Illager(illager::Goal),
    Brainy(brainy::Goal),
    Mount(mount::Goal),
    Companion(companion::Goal),
    Wildlife(wildlife::Goal),
    Village(village::Goal),
}
pub(crate) mod brainy;
pub(crate) mod classic;
pub(crate) mod companion;
pub(crate) mod illager;
pub(crate) mod mount;
pub(crate) mod undead;
pub(crate) mod village;
pub(crate) mod wildlife;

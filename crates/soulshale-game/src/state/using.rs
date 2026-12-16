use soulshale_protocol::packets::play::serverbound::Hand;

/// The item a player uses (`useItem`, `useItemRemaining`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsingItem {
    pub hand: Hand,
    /// The item used; using stops when the hand holds another one.
    pub item: u16,
    /// Ticks used so far.
    pub ticks: i32,
    /// `getUseDuration`.
    pub duration: i32,
    /// The loading sounds a crossbow played.
    pub crossbow: crate::state::crossbow::UseFlags,
    /// The used stack broke in the hand (a shield that blocked): Vanilla keeps using the
    /// emptied stack until the hand holds something else.
    pub emptied: bool,
}

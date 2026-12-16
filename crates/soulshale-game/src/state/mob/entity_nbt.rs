use soulshale_item::effect::attribute::{Attribute, Modifier};

/// The `attributes` a mob was given (by NBT or a base value change), which its save keeps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NbtAttributes(pub Vec<NbtAttribute>);

/// One `AttributeInstance.Packed`: the base value and the permanent modifiers.
#[derive(Clone, Debug, PartialEq)]
pub struct NbtAttribute {
    pub attribute: Attribute,
    pub base: f64,
    pub modifiers: Vec<Modifier>,
}

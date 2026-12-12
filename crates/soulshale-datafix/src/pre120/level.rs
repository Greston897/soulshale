//! `level.dat` of 1.12 to 1.19 (`Data`).

use soulshale_nbt::Compound;

use super::Fix;
use crate::Ctx;

/// The `Data` compound of a `level.dat` (`LEVEL`).
pub(super) fn level(data: &mut Compound, cx: Ctx) -> Fix {
    let _ = (data, cx);
    Ok(())
}

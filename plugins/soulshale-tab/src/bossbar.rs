//! The boss bar of each player (TAB's `bossbar`): one bar per viewer, shown to that viewer
//! only, with its own title. The title is set again only when it changed.

use std::collections::HashMap;

use soulshale_plugin::abi::{self, bossbars::bossbar_color, bossbars::bossbar_style};
use soulshale_plugin::{Result, Text, Uuid, raw};

use crate::config::Bossbar;

/// A bar a viewer has, with the title it shows.
#[derive(Debug)]
pub(crate) struct Shown {
    pub(crate) bar: u64,
    pub(crate) title: String,
}

/// Shows the bar to a viewer with `title` (`MiniMessage`), creating it the first time and setting
/// it again when the title changed.
pub(crate) fn update(
    bars: &mut HashMap<u128, Shown>,
    viewer: Uuid,
    settings: &Bossbar,
    title: &str,
) -> Result<()> {
    let key = viewer.to_u128();
    let display = Text::mini(title);
    let spec = abi::client::BarSpec {
        size: abi::size_of::<abi::client::BarSpec>(),
        name: display.raw(),
        progress: settings.progress.clamp(0.0, 1.0),
        color: color(&settings.color),
        style: style(&settings.style),
        flags: 0,
    };
    if let Some(shown) = bars.get_mut(&key) {
        if shown.title != title {
            raw::client::bar_set(shown.bar, &spec)?;
            title.clone_into(&mut shown.title);
        }
        return Ok(());
    }
    let bar = raw::client::bar_create(&spec)?;
    raw::client::bar_show(bar, &[viewer], true)?;
    bars.insert(
        key,
        Shown {
            bar,
            title: title.to_owned(),
        },
    );
    Ok(())
}

/// Takes every bar away and frees it.
pub(crate) fn release_all(bars: &mut HashMap<u128, Shown>) {
    for (_, shown) in bars.drain() {
        let _ = raw::client::bar_release(shown.bar);
    }
}

/// A colour name of the config; unknown names are white.
fn color(name: &str) -> u32 {
    match name.to_ascii_lowercase().as_str() {
        "pink" => bossbar_color::PINK,
        "blue" => bossbar_color::BLUE,
        "red" => bossbar_color::RED,
        "green" => bossbar_color::GREEN,
        "yellow" => bossbar_color::YELLOW,
        "purple" => bossbar_color::PURPLE,
        _ => bossbar_color::WHITE,
    }
}

/// A style name of the config; unknown names are solid.
fn style(name: &str) -> u32 {
    match name.to_ascii_lowercase().as_str() {
        "notched-6" => bossbar_style::NOTCHED_6,
        "notched-10" => bossbar_style::NOTCHED_10,
        "notched-12" => bossbar_style::NOTCHED_12,
        "notched-20" => bossbar_style::NOTCHED_20,
        _ => bossbar_style::PROGRESS,
    }
}

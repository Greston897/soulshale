//! `soulshale voice [status]`: whether the built-in voice chat runs, on which port, and who
//! has the mod, who is connected, muted or in which group.

use soulshale_net::voice::VoiceStatus;
use soulshale_protocol::text::Component;
use soulshale_protocol::text::style::{self, Rating};

use super::soulshale_cmd::{field, t};
use super::source::CommandSource;
use crate::global::Global;
use crate::voice::VoiceState;

/// Shows the voice chat's status to the sender.
pub(super) fn run(source: &CommandSource, global: &Global) -> i32 {
    let mut lines = vec![style::header(t("voice.title", "Voice chat", vec![]))];
    match global.edge.voice.get() {
        Some(VoiceState::Running(voice)) => lines.extend(running(&voice.status())),
        Some(VoiceState::Off(why)) => {
            lines.push(field(
                "voice.state",
                "State",
                style::rated("not running", Rating::Bad),
            ));
            lines.push(style::item(style::value(why.clone())));
        }
        None => {
            lines.push(field(
                "voice.state",
                "State",
                style::rated("off", Rating::Fair),
            ));
            lines.push(style::text(t(
                "voice.explain",
                "Players with the Simple Voice Chat mod talk to the players around them. Turn \
                 it on with voice.enabled = true in soulshale.toml and restart the server.",
                vec![],
            )));
        }
    }
    let count = lines.len();
    for line in lines {
        source.send_system(&global.parts(), line);
    }
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// The lines of a running voice chat.
fn running(s: &VoiceStatus) -> Vec<Component> {
    let with_mod = s.players.iter().filter(|p| p.has_mod).count();
    let connected = s.players.iter().filter(|p| p.connected).count();
    let mut lines = vec![
        field(
            "voice.state",
            "State",
            style::rated(format!("on, UDP port {}", s.port), Rating::Good),
        ),
        field(
            "voice.players",
            "Players",
            style::value(format!(
                "{connected} connected, {with_mod} with the mod, {} online",
                s.players.len()
            )),
        ),
        field(
            "voice.traffic",
            "Traffic",
            style::value(format!(
                "{} packets in, {} out ({:.1} MB), {} group{}",
                s.packets_in,
                s.packets_out,
                mega(s.bytes_out),
                s.groups,
                if s.groups == 1 { "" } else { "s" }
            )),
        ),
    ];
    if with_mod == 0 {
        lines.push(style::text(t(
            "voice.no_mod",
            "Nobody has the Simple Voice Chat mod (2.6) yet.",
            vec![],
        )));
    }
    for p in s.players.iter().filter(|p| p.has_mod) {
        let (state, rating) = match (p.connected, p.disabled) {
            (true, false) => ("connected", Rating::Good),
            (true, true) => ("voice off", Rating::Fair),
            (false, _) => ("not connected", Rating::Bad),
        };
        let mut line = style::name(p.name.clone())
            .append(Component::text(" "))
            .append(style::rated(state, rating));
        if let Some(group) = &p.group {
            line = line
                .append(style::separator())
                .append(style::value(format!("group {group}")));
        }
        lines.push(style::item(line));
    }
    lines
}

#[allow(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "a byte count shown with one decimal"
)]
fn mega(bytes: u64) -> f64 {
    bytes as f64 / 1_000_000.0
}

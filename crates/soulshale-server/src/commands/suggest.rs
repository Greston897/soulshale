//! The answers to the players' tab completion requests, with plugins' `TAB_COMPLETE` handlers
//! and suggestion providers that may wait.

use soulshale_game::entities::Entities;
use soulshale_world::entity::EntityId;

use super::{CommandSource, SourceKind, player_source};
use crate::global::Global;
use crate::world::WorldId;

/// Answers the latest tab completion request of each player of this world, once per tick
/// (`ServerCommandSuggestionsProvider`). While a plugin listens to `TAB_COMPLETE` or has
/// suggestion providers that may wait (`ASYNC_SUGGEST`), the answers are made on a plugin
/// thread, off the tick.
pub(crate) fn answer_suggestions(entities: &mut Entities, global: &Global, world: WorldId) {
    let pending: Vec<(EntityId, i32, String)> = entities
        .all_players_mut()
        .filter_map(|(id, p)| {
            p.connection
                .chat
                .suggestion
                .take()
                .map(|(rid, cmd)| (id, rid, cmd))
        })
        .collect();
    if pending.is_empty() {
        return;
    }
    let background = global.plugins.async_suggestions()
        || global
            .plugins
            .wants(soulshale_abi::events::event::TAB_COMPLETE);
    for (id, request, line) in pending {
        let Some(source) = player_source(entities, global, id, world) else {
            continue;
        };
        if background && let Some(owned) = global.arc() {
            // Dropped unanswered only while the server stops.
            let job = move || answer_suggestion(&owned, &source, request, &line);
            global.plugins.run_in_background(Box::new(job));
            continue;
        }
        answer_suggestion(global, &source, request, &line);
    }
}

/// The suggestions of one request of a player, after `TAB_COMPLETE`.
fn answer_suggestion(global: &Global, source: &CommandSource, request: i32, line: &str) {
    let SourceKind::Player { sink, uuid, .. } = &source.kind else {
        return;
    };
    let max = global.commands().limits().max_suggestions;
    let mut suggestions = global.commands().suggest(line, source);
    let texts: Vec<&str> = suggestions
        .list
        .iter()
        .take(max)
        .map(|s| s.text.as_str())
        .collect();
    let mut start = u32::try_from(suggestions.start).unwrap_or(0);
    match global.plugins.tab_complete(*uuid, line, &mut start, &texts) {
        None | Some(Ok(None)) => {}
        Some(Err(())) => return,
        Some(Ok(Some(json))) => {
            let start = usize::try_from(start)
                .ok()
                .filter(|&s| line.is_char_boundary(s))
                .unwrap_or(line.len());
            suggestions = plugin_suggestions(&json, start, line.len());
        }
    }
    sink.send(&suggestions.to_packet(request, line, max));
}

/// The suggestions a `TAB_COMPLETE` handler set: a JSON array of strings or of
/// `{"text", "tooltip"}`, replacing `start..end`.
fn plugin_suggestions(json: &str, start: usize, end: usize) -> soulshale_command::Suggestions {
    let entries = serde_json::from_str::<serde_json::Value>(json).unwrap_or_default();
    let list = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let (text, tooltip) = match e {
                serde_json::Value::String(t) => (t.clone(), None),
                serde_json::Value::Object(o) => (
                    o.get("text")?.as_str()?.to_owned(),
                    o.get("tooltip")
                        .map(soulshale_protocol::text::Component::from_json),
                ),
                _ => return None,
            };
            Some(soulshale_command::Suggestion {
                start,
                end,
                text,
                tooltip,
                int: None,
            })
        })
        .collect();
    soulshale_command::Suggestions { start, end, list }
}

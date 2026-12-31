//! TAB's `%placeholders%`: what a design, a line or a condition may read, resolved per player
//! and per timer call. Conditions take TAB's forms (`%world%=world`, `%ping%>=100`,
//! `%world%=a;%group%=admin` for *and*, `||` between alternatives).

use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Animation;
use crate::text;

/// Everything a placeholder can read: one player, one moment.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Snap<'a> {
    /// The server's memory in megabytes (`%memory-used%`) and its limit (`%memory-max%`).
    pub(crate) memory_used: u64,
    pub(crate) memory_max: Option<u64>,
    /// Timer calls since the plugin was enabled (drives the animations).
    pub(crate) tick: u64,
    pub(crate) animations: &'a [Animation],
    pub(crate) name: &'a str,
    pub(crate) ping: i32,
    pub(crate) world: &'a str,
    pub(crate) group: &'a str,
    pub(crate) health: f64,
    pub(crate) online: u32,
    pub(crate) max_players: u32,
    pub(crate) world_online: u32,
    pub(crate) staff_online: u32,
    pub(crate) mspt: f64,
    pub(crate) tps: f64,
}

/// `template` with every placeholder replaced, as `MiniMessage`.
pub(crate) fn resolve(snap: &Snap<'_>, template: &str) -> String {
    expand(snap, template, true)
}

/// `template` with every placeholder replaced, as plain text (conditions compare with this).
pub(crate) fn plain(snap: &Snap<'_>, template: &str) -> String {
    expand(snap, template, false)
}

/// Whether a display condition holds; an empty one always does.
pub(crate) fn matches(snap: &Snap<'_>, condition: &str) -> bool {
    let condition = condition.trim();
    if condition.is_empty() {
        return true;
    }
    condition
        .split("||")
        .any(|part| part.split(';').all(|test| holds(snap, test)))
}

fn expand(snap: &Snap<'_>, template: &str, markup: bool) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('%') {
        push(&mut out, &rest[..start], markup);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            // An unpaired `%`: the rest is text.
            push(&mut out, &rest[start..], markup);
            return out;
        };
        let token = &after[..end];
        if let Some(value) = value(snap, token) {
            out.push_str(&value);
        } else {
            // An unknown placeholder stays as it is written.
            out.push('%');
            out.push_str(token);
            out.push('%');
        }
        rest = &after[end + 1..];
    }
    push(&mut out, rest, markup);
    out
}

/// Adds a literal part of the template, converting its legacy codes when the result is markup.
fn push(out: &mut String, part: &str, markup: bool) {
    if markup {
        out.push_str(&text::mini(part));
    } else {
        out.push_str(part);
    }
}

fn value(snap: &Snap<'_>, token: &str) -> Option<String> {
    Some(match token {
        "player" | "displayname" => snap.name.to_owned(),
        "ping" => snap.ping.to_string(),
        "world" => snap.world.to_owned(),
        "group" => snap.group.to_owned(),
        "health" => format!("{:.1}", snap.health),
        "online" => snap.online.to_string(),
        "max_players" | "maxplayers" => snap.max_players.to_string(),
        "worldonline" => snap.world_online.to_string(),
        "staffonline" => snap.staff_online.to_string(),
        "memory-used" => snap.memory_used.to_string(),
        "memory-max" => snap
            .memory_max
            .map_or_else(|| "unlimited".to_owned(), |max| max.to_string()),
        "mspt" => format!("{:.1}", snap.mspt),
        "tps" => format!("{:.2}", snap.tps),
        "time" => clock().0,
        "date" => clock().1,
        _ => frame(snap, token.strip_prefix("animation:")?)?,
    })
}

/// The frame an animation shows at this tick.
fn frame(snap: &Snap<'_>, name: &str) -> Option<String> {
    let animation = snap.animations.iter().find(|a| a.name == name)?;
    if animation.frames.is_empty() {
        return None;
    }
    let step = snap.tick / animation.interval_ticks.max(1);
    let index = usize::try_from(step % animation.frames.len() as u64).ok()?;
    animation.frames.get(index).cloned()
}

fn holds(snap: &Snap<'_>, test: &str) -> bool {
    let test = test.trim();
    if test.is_empty() {
        return true;
    }
    let Some((left, operator, right)) = split_operator(test) else {
        // A bare `%x%` holds when it is neither empty nor a false word.
        let value = plain(snap, test);
        return !matches!(value.as_str(), "" | "0" | "false" | "no");
    };
    compare(&plain(snap, left), operator, &plain(snap, right.trim()))
}

/// The comparison of a condition, longest operator first (`>=` before `>` and `=`).
fn split_operator(test: &str) -> Option<(&str, &str, &str)> {
    for operator in [">=", "<=", "!=", "=", ">", "<"] {
        if let Some(at) = test.find(operator) {
            return Some((&test[..at], operator, &test[at + operator.len()..]));
        }
    }
    None
}

fn compare(left: &str, operator: &str, right: &str) -> bool {
    match operator {
        "=" => left == right,
        "!=" => left != right,
        _ => match (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
            (Ok(left), Ok(right)) => match operator {
                ">=" => left >= right,
                "<=" => left <= right,
                ">" => left > right,
                "<" => left < right,
                _ => false,
            },
            _ => false,
        },
    }
}

/// The UTC clock and date: `(14:03:27, 2026-12-28)`.
fn clock() -> (String, String) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    (
        format!(
            "{:02}:{:02}:{:02}",
            rest / 3_600,
            (rest % 3_600) / 60,
            rest % 60
        ),
        format!("{year:04}-{month:02}-{day:02}"),
    )
}

/// Days since 1970-01-01 as `(year, month, day)` (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (
        year,
        u32::try_from(month).unwrap_or(0),
        u32::try_from(day).unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(animations: &[Animation]) -> Snap<'_> {
        Snap {
            memory_used: 512,
            memory_max: Some(2048),
            tick: 0,
            animations,
            name: "Steve",
            ping: 42,
            world: "world",
            group: "admin",
            health: 17.5,
            online: 3,
            max_players: 20,
            world_online: 2,
            staff_online: 1,
            mspt: 1.25,
            tps: 19.98,
        }
    }

    #[test]
    fn placeholders_are_replaced() {
        let snap = snap(&[]);
        assert_eq!(
            resolve(&snap, "&e%player% &7%ping%ms of %online%/%max_players%"),
            "<yellow>Steve <gray>42ms of 3/20"
        );
        assert_eq!(
            resolve(&snap, "%world%/%group% %health%"),
            "world/admin 17.5"
        );
        assert_eq!(resolve(&snap, "%mspt% %tps%"), "1.2 19.98");
        assert_eq!(resolve(&snap, "%memory-used%/%memory-max%"), "512/2048");
    }

    #[test]
    fn unknown_placeholders_stay() {
        let snap = snap(&[]);
        assert_eq!(resolve(&snap, "%nonsense% %"), "%nonsense% %");
        // The date is today's, UTC.
        assert_eq!(resolve(&snap, "%date%").len(), 10);
    }

    #[test]
    fn animations_step_with_the_tick() {
        let animations = [Animation {
            name: "spin".to_owned(),
            interval_ticks: 2,
            frames: vec!["a".to_owned(), "b".to_owned()],
        }];
        let mut snap = snap(&animations);
        assert_eq!(resolve(&snap, "%animation:spin%"), "a");
        snap.tick = 2;
        assert_eq!(resolve(&snap, "%animation:spin%"), "b");
        snap.tick = 4;
        assert_eq!(resolve(&snap, "%animation:spin%"), "a");
        assert_eq!(resolve(&snap, "%animation:missing%"), "%animation:missing%");
    }

    #[test]
    fn conditions() {
        let snap = snap(&[]);
        assert!(matches(&snap, ""));
        assert!(matches(&snap, "%world%=world"));
        assert!(!matches(&snap, "%world%=test"));
        assert!(matches(&snap, "%world%!=test"));
        assert!(matches(&snap, "%ping%>=42"));
        assert!(!matches(&snap, "%ping%>100"));
        assert!(matches(&snap, "%group%=admin;%world%=world"));
        assert!(!matches(&snap, "%group%=vip;%world%=world"));
        assert!(matches(&snap, "%group%=vip||%world%=world"));
    }

    #[test]
    fn dates_are_civil() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_569), (2026, 4, 26));
        assert_eq!(civil_from_days(20_815), (2026, 12, 28));
    }
}

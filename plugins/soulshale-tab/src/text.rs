//! TAB writes its designs in legacy `&` codes (`&3`, `&l`, `&r`); the client takes `MiniMessage`
//! (`<dark_aqua>`, `<bold>`, `<reset>`), so every configured text goes through [`mini`] first.
//! Strings that already are `MiniMessage` pass through unchanged, so both may be mixed.

/// The sixteen legacy colour codes, in `&0`..`&f` order.
const COLORS: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];

/// The legacy format codes `&k`..`&o`.
const FORMATS: [(char, &str); 5] = [
    ('k', "obfuscated"),
    ('l', "bold"),
    ('m', "strikethrough"),
    ('n', "underlined"),
    ('o', "italic"),
];

/// Turns the legacy codes of `input` into `MiniMessage` tags.
pub(crate) fn mini(input: &str) -> String {
    // One pass over the bytes: only `&` starts a code, everything else is copied unchanged.
    let mut out = String::with_capacity(input.len() + 16);
    let mut rest = input;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let Some(code) = after.chars().next() else {
            // A trailing `&` stays as it is.
            out.push('&');
            return out;
        };
        match code {
            '0'..='9' | 'a'..='f' | 'A'..='F' => {
                let index = if code.is_ascii_digit() {
                    code as usize - '0' as usize
                } else {
                    code.to_ascii_lowercase() as usize - 'a' as usize + 10
                };
                out.push('<');
                out.push_str(COLORS[index]);
                out.push('>');
                rest = &after[1..];
            }
            'r' | 'R' => {
                out.push_str("<reset>");
                rest = &after[1..];
            }
            '#' => match hex(after) {
                Some((hex, len)) => {
                    out.push_str("<#");
                    out.push_str(&hex);
                    out.push('>');
                    rest = &after[len..];
                }
                None => {
                    // Not `&#RRGGBB`: keep the text.
                    out.push('&');
                    rest = after;
                }
            },
            _ => match FORMATS
                .iter()
                .find(|(c, _)| *c == code.to_ascii_lowercase())
            {
                Some((_, tag)) => {
                    out.push('<');
                    out.push_str(tag);
                    out.push('>');
                    rest = &after[1..];
                }
                None => {
                    // `&` before anything else (`&7 &8`) is a plain ampersand.
                    out.push('&');
                    rest = after;
                }
            },
        }
    }
    out.push_str(rest);
    out
}

/// `#RRGGBB` after `&#`: the digits (lowercased) and how many bytes they took.
fn hex(after: &str) -> Option<(String, usize)> {
    let digits: String = after[1..].chars().take(6).collect();
    if digits.len() < 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some((digits.to_ascii_lowercase(), 7))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_and_formats_become_tags() {
        assert_eq!(
            mini("&3&lSoulshale&r &7online"),
            "<dark_aqua><bold>Soulshale<reset> <gray>online"
        );
        assert_eq!(mini("&6&oHello"), "<gold><italic>Hello");
    }

    #[test]
    fn mini_message_passes_through() {
        assert_eq!(
            mini("<gold>Hi</gold> &e&l!"),
            "<gold>Hi</gold> <yellow><bold>!"
        );
    }

    #[test]
    fn hex_codes() {
        assert_eq!(mini("&#E0B11EHi"), "<#e0b11e>Hi");
        // Too short for a colour: left alone.
        assert_eq!(mini("&#E0BHi"), "&#E0BHi");
    }

    #[test]
    fn lone_ampersands_stay() {
        assert_eq!(mini("A & B"), "A & B");
        assert_eq!(mini("end&"), "end&");
    }
}

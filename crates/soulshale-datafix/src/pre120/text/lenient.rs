//! Gson's lenient JSON parsing (`JsonParser.parseString`, Gson 2.14) and `GsonHelper.toStableString`
//! of what it parses. Strings are kept as UTF-16 like Java's, so keys sort like `String.compareTo`.

use std::collections::BTreeMap;

use crate::text::json_string;

/// `JsonReader`'s default nesting limit.
const NESTING_LIMIT: usize = 255;
/// `JsonReader.BUFFER_SIZE`: a number literal this long is read as an unquoted string.
const BUFFER_SIZE: usize = 1024;

/// A parsed JSON element (`JsonElement`); numbers keep their text (`LazilyParsedNumber`).
pub(super) enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(Vec<u16>),
    Array(Vec<Json>),
    Object(BTreeMap<Vec<u16>, Json>),
}

impl Json {
    /// `JsonElement.getAsString` of a primitive, `None` for arrays, objects and null.
    pub(super) fn primitive_string(&self) -> Option<String> {
        match self {
            Json::Bool(v) => Some(v.to_string()),
            Json::Number(text) => Some(text.clone()),
            Json::String(s) => Some(String::from_utf16_lossy(s)),
            Json::Null | Json::Array(_) | Json::Object(_) => None,
        }
    }

    /// `GsonHelper.toStableString`: compact, object keys sorted.
    pub(super) fn to_stable_string(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Json::Number(text) => out.push_str(text),
            Json::String(s) => json_string(&String::from_utf16_lossy(s), out),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(members) => {
                out.push('{');
                for (i, (name, value)) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    json_string(&String::from_utf16_lossy(name), out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

/// `JsonParser.parseString`: one element read leniently, then nothing but whitespace (the
/// check for the end of the document runs after the strictness was set back to legacy strict,
/// so trailing comments fail too). `None` where Gson throws a `JsonParseException`.
pub(super) fn parse(text: &str) -> Option<Json> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut parser = Parser {
        s: &units,
        pos: 0,
        depth: 0,
    };
    let c = parser.required().ok()?;
    if matches!(ch(c), ']' | ',' | ';') {
        return None;
    }
    let value = parser.value(c).ok()?;
    parser.s[parser.pos..]
        .iter()
        .all(|&c| matches!(ch(c), ' ' | '\n' | '\r' | '\t'))
        .then_some(value)
}

/// A `MalformedJsonException` (or an end of input inside an element).
struct Malformed;

type Read<T> = Result<T, Malformed>;

/// The character of an ASCII UTF-16 unit, `\u{80}` for every other unit (none of them is special
/// to the reader).
fn ch(c: u16) -> char {
    u8::try_from(c)
        .ok()
        .filter(u8::is_ascii)
        .map_or('\u{80}', char::from)
}

/// `JsonReader.isLiteral` (lenient).
fn is_literal(c: u16) -> bool {
    !matches!(
        ch(c),
        '#' | '/'
            | ';'
            | '='
            | '\\'
            | '\t'
            | '\n'
            | '\u{c}'
            | '\r'
            | ' '
            | ','
            | ':'
            | '['
            | ']'
            | '{'
            | '}'
    )
}

struct Parser<'a> {
    s: &'a [u16],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn at(&self, i: usize) -> Option<u16> {
        self.s.get(i).copied()
    }

    /// `nextNonWhitespace`: skips whitespace and comments; `None` at the end of the input.
    fn next_non_whitespace(&mut self) -> Read<Option<u16>> {
        while let Some(c) = self.at(self.pos) {
            self.pos += 1;
            match ch(c) {
                ' ' | '\n' | '\r' | '\t' => {}
                '/' => match self.at(self.pos).map(ch) {
                    Some('*') => {
                        self.pos += 1;
                        let end = (self.pos..self.s.len().saturating_sub(1))
                            .find(|&i| ch(self.s[i]) == '*' && self.at(i + 1).map(ch) == Some('/'));
                        self.pos = end.ok_or(Malformed)? + 2;
                    }
                    Some('/') => {
                        self.pos += 1;
                        self.skip_to_end_of_line();
                    }
                    _ => return Ok(Some(c)),
                },
                '#' => self.skip_to_end_of_line(),
                _ => return Ok(Some(c)),
            }
        }
        Ok(None)
    }

    /// The next non-whitespace unit; the end of the input is an error (`EOFException`).
    fn required(&mut self) -> Read<u16> {
        self.next_non_whitespace()?.ok_or(Malformed)
    }

    fn skip_to_end_of_line(&mut self) {
        while let Some(c) = self.at(self.pos) {
            self.pos += 1;
            if matches!(ch(c), '\n' | '\r') {
                break;
            }
        }
    }

    /// A value starting with `c` (already consumed); `]`, `,` and `;` are handled by callers.
    fn value(&mut self, c: u16) -> Read<Json> {
        match ch(c) {
            '"' | '\'' => self.quoted(c).map(Json::String),
            '[' => self.array(),
            '{' => self.object(),
            _ => {
                self.pos -= 1;
                if let Some(keyword) = self.keyword() {
                    Ok(keyword)
                } else if let Some(number) = self.number() {
                    Ok(Json::Number(number))
                } else if is_literal(c) {
                    Ok(Json::String(self.unquoted()))
                } else {
                    Err(Malformed)
                }
            }
        }
    }

    /// `push` of a new array or object.
    fn enter(&mut self) -> Read<()> {
        if self.depth >= NESTING_LIMIT {
            return Err(Malformed);
        }
        self.depth += 1;
        Ok(())
    }

    fn array(&mut self) -> Read<Json> {
        self.enter()?;
        let mut items = Vec::new();
        let c = self.required()?;
        match ch(c) {
            ']' => {
                self.depth -= 1;
                return Ok(Json::Array(items));
            }
            // A 0-length literal in an array means null.
            ',' | ';' => {
                self.pos -= 1;
                items.push(Json::Null);
            }
            _ => items.push(self.value(c)?),
        }
        loop {
            match ch(self.required()?) {
                ',' | ';' => {}
                ']' => break,
                _ => return Err(Malformed),
            }
            let c = self.required()?;
            if matches!(ch(c), ']' | ',' | ';') {
                self.pos -= 1;
                items.push(Json::Null);
            } else {
                items.push(self.value(c)?);
            }
        }
        self.depth -= 1;
        Ok(Json::Array(items))
    }

    fn object(&mut self) -> Read<Json> {
        self.enter()?;
        let mut members = BTreeMap::new();
        let mut first = true;
        loop {
            if !first {
                match ch(self.required()?) {
                    ',' | ';' => {}
                    '}' => break,
                    _ => return Err(Malformed),
                }
            }
            let c = self.required()?;
            let name = match ch(c) {
                '"' | '\'' => self.quoted(c)?,
                '}' if first => break,
                _ if is_literal(c) => {
                    self.pos -= 1;
                    self.unquoted()
                }
                _ => return Err(Malformed),
            };
            match ch(self.required()?) {
                ':' => {}
                '=' => {
                    if self.at(self.pos).map(ch) == Some('>') {
                        self.pos += 1;
                    }
                }
                _ => return Err(Malformed),
            }
            let c = self.required()?;
            if matches!(ch(c), ']' | ',' | ';') {
                return Err(Malformed);
            }
            let value = self.value(c)?;
            members.insert(name, value);
            first = false;
        }
        self.depth -= 1;
        Ok(Json::Object(members))
    }

    /// `peekKeyword`: `true`, `false` or `null`, each letter in either case, not followed by a
    /// literal character.
    fn keyword(&mut self) -> Option<Json> {
        let (lower, upper, value) = match ch(self.at(self.pos)?) {
            't' | 'T' => ("true", "TRUE", Json::Bool(true)),
            'f' | 'F' => ("false", "FALSE", Json::Bool(false)),
            'n' | 'N' => ("null", "NULL", Json::Null),
            _ => return None,
        };
        for (i, (l, u)) in lower.chars().zip(upper.chars()).enumerate() {
            let c = ch(self.at(self.pos + i)?);
            if c != l && c != u {
                return None;
            }
        }
        if self.at(self.pos + lower.len()).is_some_and(is_literal) {
            return None;
        }
        self.pos += lower.len();
        Some(value)
    }

    /// `peekNumber`: the text of a JSON number (leading zeros are not one), `None` for a
    /// literal.
    fn number(&mut self) -> Option<String> {
        // The states of Gson: 0 none, 1 sign, 2 digit, 3 decimal point, 4 fraction digit,
        // 5 exponent marker, 6 exponent sign, 7 exponent digit.
        let mut last = 0;
        // Gson's negated value; it wraps like Java's `long`, and a digit after a value of 0 (a
        // leading zero, or a wrapped overflow) makes the token a literal.
        let mut value: i64 = 0;
        let mut i = 0;
        loop {
            if i == BUFFER_SIZE {
                return None;
            }
            let Some(c) = self.at(self.pos + i) else {
                break;
            };
            match ch(c) {
                '+' if last == 5 => last = 6,
                '-' if last == 0 => last = 1,
                '-' if last == 5 => last = 6,
                '.' if last == 2 => last = 3,
                'e' | 'E' if last == 2 || last == 4 => last = 5,
                '+' | '-' | '.' | 'e' | 'E' => return None,
                '0'..='9' => match last {
                    0 | 1 => {
                        value = -i64::from(c - u16::from(b'0'));
                        last = 2;
                    }
                    2 if value == 0 => return None,
                    2 => {
                        let digit = i64::from(c - u16::from(b'0'));
                        value = value.wrapping_mul(10).wrapping_sub(digit);
                    }
                    3 => last = 4,
                    5 | 6 => last = 7,
                    _ => {}
                },
                _ if is_literal(c) => return None,
                _ => break,
            }
            i += 1;
        }
        if !matches!(last, 2 | 4 | 7) {
            return None;
        }
        let text = String::from_utf16_lossy(&self.s[self.pos..self.pos + i]);
        self.pos += i;
        Some(text)
    }

    /// `nextUnquotedValue`.
    fn unquoted(&mut self) -> Vec<u16> {
        let start = self.pos;
        while self.at(self.pos).is_some_and(is_literal) {
            self.pos += 1;
        }
        self.s[start..self.pos].to_vec()
    }

    /// `nextQuotedValue` after the opening `quote`.
    fn quoted(&mut self, quote: u16) -> Read<Vec<u16>> {
        let mut out = Vec::new();
        loop {
            let c = self.at(self.pos).ok_or(Malformed)?;
            self.pos += 1;
            if c == quote {
                return Ok(out);
            }
            if ch(c) == '\\' {
                out.push(self.escape()?);
            } else {
                out.push(c);
            }
        }
    }

    /// `readEscapeCharacter` (lenient: `\'` and an escaped line break are allowed).
    fn escape(&mut self) -> Read<u16> {
        let c = self.at(self.pos).ok_or(Malformed)?;
        self.pos += 1;
        Ok(match ch(c) {
            '\n' | '\'' | '"' | '/' | '\\' => c,
            'b' => 0x08,
            'f' => 0x0c,
            'n' => 0x0a,
            'r' => 0x0d,
            't' => 0x09,
            'u' => {
                let digits = self.s.get(self.pos..self.pos + 4).ok_or(Malformed)?;
                let mut value = 0u16;
                for &d in digits {
                    let digit = ch(d).to_digit(16).ok_or(Malformed)?;
                    value = value << 4 | u16::try_from(digit).map_err(|_| Malformed)?;
                }
                self.pos += 4;
                value
            }
            _ => return Err(Malformed),
        })
    }
}

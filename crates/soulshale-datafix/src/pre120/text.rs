//! Text of 1.12 to 1.19: plain strings to JSON text components, sign lines, book pages.

mod lenient;

use crate::text::json_string;

/// `LegacyComponentDataFixUtils.createTextComponentJson`: `{"text":"…"}` as Gson's stable
/// string.
pub(super) fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 11);
    out.push_str("{\"text\":");
    json_string(text, &mut out);
    out.push('}');
    out
}

/// `LegacyComponentDataFixUtils.rewriteFromLenient`: a lenient JSON component (or plain text)
/// as a strict JSON component.
pub(super) fn rewrite_from_lenient(text: &str) -> String {
    if text.is_empty() || text == "null" {
        return plain_json("");
    }
    let bytes = text.as_bytes();
    let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
    if matches!((first, last), (b'"', b'"') | (b'{', b'}') | (b'[', b']'))
        && let Some(json) = lenient::parse(text)
    {
        return match json.primitive_string() {
            Some(string) => plain_json(&string),
            None => json.to_stable_string(),
        };
    }
    plain_json(text)
}

#[cfg(test)]
mod tests {
    use super::{plain_json, rewrite_from_lenient};

    #[test]
    fn plain() {
        assert_eq!(
            plain_json("a\"b\\c\n\u{1}"),
            r#"{"text":"a\"b\\c\n\u0001"}"#
        );
    }

    #[test]
    fn lenient() {
        let cases = [
            ("", r#"{"text":""}"#),
            ("null", r#"{"text":""}"#),
            ("hello", r#"{"text":"hello"}"#),
            ("\"", r#"{"text":"\""}"#),
            ("\"quoted\"", r#"{"text":"quoted"}"#),
            (
                r#"{"text":"a","color":"red"}"#,
                r#"{"color":"red","text":"a"}"#,
            ),
            (
                "{text:'a', bold: True; italic=>false}",
                r#"{"bold":true,"italic":false,"text":"a"}"#,
            ),
            ("[1,,2.50,-0,1e5]", "[1,null,2.50,-0,1e5]"),
            ("[007, abc]", r#"["007","abc"]"#),
            (
                "[-9223372036854775808007]",
                r#"["-9223372036854775808007"]"#,
            ),
            (r#"{"a":1} {"b":2}"#, r#"{"text":"{\"a\":1} {\"b\":2}"}"#),
            ("{/* c */\"a\":[1,]# x\n}", r#"{"a":[1,null]}"#),
            (r#"{"a":1,}"#, r#"{"text":"{\"a\":1,}"}"#),
            (r#"{"a":1,"a":2}"#, r#"{"a":2}"#),
            (r#"["é\x"]"#, r#"{"text":"[\"é\\x\"]"}"#),
            (r#"["é\'"]"#, r#"["é'"]"#),
            ("[\"\\u0041\\ud83d\\ude00\"]", "[\"A😀\"]"),
        ];
        for (input, expected) in cases {
            assert_eq!(rewrite_from_lenient(input), expected, "{input}");
        }
    }

    #[test]
    fn nesting_limit() {
        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert_eq!(rewrite_from_lenient(&deep(255)), deep(255));
        assert!(rewrite_from_lenient(&deep(256)).starts_with("{\"text\":"));
    }
}

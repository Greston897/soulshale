//! Text of 1.12 to 1.19: plain strings to JSON text components, sign lines, book pages.

/// `LegacyComponentDataFixUtils.createTextComponentJson`: `{"text":"…"}` as Gson's stable
/// string.
pub(super) fn plain_json(text: &str) -> String {
    let _ = text;
    String::new()
}

/// `LegacyComponentDataFixUtils.rewriteFromLenient`: a lenient JSON component (or plain text)
/// as a strict JSON component.
pub(super) fn rewrite_from_lenient(text: &str) -> String {
    let _ = text;
    String::new()
}

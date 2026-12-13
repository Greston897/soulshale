//! JSON and NBT, converted the way Vanilla's codecs read them.

/// JSON as NBT the way Vanilla's codecs read it back: integers as `Int` (`Long` if too large),
/// other numbers as `Double`, booleans as `Byte`; `null` becomes an empty compound.
pub fn json_to_nbt(json: &serde_json::Value) -> soulshale_nbt::Tag {
    use serde_json::Value;
    use soulshale_nbt::Tag;
    match json {
        Value::Null => Tag::Compound(soulshale_nbt::Compound::new()),
        Value::Bool(b) => Tag::from(*b),
        Value::Number(n) => match n.as_i64() {
            Some(v) => i32::try_from(v).map_or(Tag::Long(v), Tag::Int),
            None => Tag::Double(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(items) => {
            Tag::List(soulshale_nbt::List(items.iter().map(json_to_nbt).collect()))
        }
        Value::Object(map) => {
            let mut c = soulshale_nbt::Compound::with_capacity(map.len());
            for (k, v) in map {
                c.insert(k.clone(), json_to_nbt(v));
            }
            Tag::Compound(c)
        }
    }
}

/// NBT as JSON for the data-driven parsers (numbers stay numbers, `Byte` too).
pub fn nbt_to_json(tag: &soulshale_nbt::Tag) -> serde_json::Value {
    use serde_json::Value;
    use soulshale_nbt::Tag;
    match tag {
        Tag::Byte(v) => Value::from(*v),
        Tag::Short(v) => Value::from(*v),
        Tag::Int(v) => Value::from(*v),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => Value::from(*v),
        Tag::Double(v) => Value::from(*v),
        Tag::String(s) => Value::String(s.clone()),
        Tag::ByteArray(v) => v.iter().map(|&b| Value::from(b)).collect(),
        Tag::IntArray(v) => v.iter().map(|&b| Value::from(b)).collect(),
        Tag::LongArray(v) => v.iter().map(|&b| Value::from(b)).collect(),
        Tag::List(list) => list.0.iter().map(nbt_to_json).collect(),
        Tag::Compound(c) => Value::Object(
            c.iter()
                .map(|(k, v)| (k.to_owned(), nbt_to_json(v)))
                .collect(),
        ),
    }
}

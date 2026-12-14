//! Static (built-in) registries with their protocol ids.
//!
//! One `static` per registry, named after it (`BLOCK`, `ITEM`, `WORLDGEN_BIOME_SOURCE`, …), and
//! [`ALL`] with every registry sorted by name.

pub use crate::generated::registries::*;

/// A static registry: entry names in protocol id order.
#[derive(Debug)]
pub struct Registry {
    pub name: &'static str,
    /// Id of the registry itself in `minecraft:root`.
    pub protocol_id: u32,
    /// Default entry of a defaulted registry.
    pub default: Option<&'static str>,
    /// Entry names; the index is the protocol id.
    pub entries: &'static [&'static str],
    /// Entry ids sorted by name, for lookups.
    pub sorted: &'static [u16],
}

/// The namespace and path of `name` as `Identifier.parse` splits it: the namespace defaults
/// to `minecraft` when there is no `:` or nothing before it.
pub fn split_identifier(name: &str) -> (&str, &str) {
    match name.split_once(':') {
        Some((namespace, path)) if !namespace.is_empty() => (namespace, path),
        Some((_, path)) => ("minecraft", path),
        None => ("minecraft", name),
    }
}

/// `name` as a full identifier (`namespace:path`, [`split_identifier`]); borrowed when it
/// already is one.
pub fn qualify(name: &str) -> std::borrow::Cow<'_, str> {
    match split_identifier(name) {
        (namespace, path) if namespace.len() + 1 + path.len() == name.len() => name.into(),
        (namespace, path) => format!("{namespace}:{path}").into(),
    }
}

/// `true` if `name` read as an identifier ([`split_identifier`]) is the full name `full`
/// (`namespace:path`).
pub fn is_identifier(full: &str, name: &str) -> bool {
    let (namespace, path) = split_identifier(name);
    full.len() == namespace.len() + 1 + path.len()
        && full.starts_with(namespace)
        && full[namespace.len()..].starts_with(':')
        && full.ends_with(path)
}

impl Registry {
    /// Protocol id of `name`, read as a Vanilla identifier (`Identifier.parse`): without a
    /// namespace (`stone`, `:stone`) it is `minecraft:stone`.
    pub fn id(&self, name: &str) -> Option<u16> {
        let (namespace, path) = split_identifier(name);
        let i = if namespace.len() + 1 + path.len() == name.len() {
            // Written with its namespace: compare the name as it is.
            self.sorted
                .binary_search_by(|&i| self.entries[usize::from(i)].cmp(name))
        } else {
            let full = namespace.bytes().chain(*b":").chain(path.bytes());
            self.sorted
                .binary_search_by(|&i| self.entries[usize::from(i)].bytes().cmp(full.clone()))
        }
        .ok()?;
        Some(self.sorted[i])
    }

    /// Name of the entry with protocol id `id`.
    #[inline]
    pub fn name(&self, id: u16) -> Option<&'static str> {
        self.entries.get(usize::from(id)).copied()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks a registry up by name, e.g. `minecraft:block`.
    pub fn by_name(name: &str) -> Option<&'static Registry> {
        ALL.binary_search_by(|r| r.name.cmp(name))
            .ok()
            .map(|i| ALL[i])
    }
}

#[cfg(test)]
mod tests {
    use super::qualify;

    /// `Identifier.parse`: no namespace or an empty one is `minecraft`.
    #[test]
    fn qualify_like_identifier_parse() {
        assert_eq!(qualify("stone"), "minecraft:stone");
        assert_eq!(qualify(":stone"), "minecraft:stone");
        assert_eq!(qualify("minecraft:stone"), "minecraft:stone");
        assert_eq!(qualify("pack:a/b"), "pack:a/b");
        assert!(matches!(qualify("pack:a"), std::borrow::Cow::Borrowed(_)));
    }
}

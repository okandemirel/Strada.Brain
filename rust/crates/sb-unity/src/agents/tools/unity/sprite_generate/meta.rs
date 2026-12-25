//! Unity `.meta`: sprite import settings.

/// The importer settings of a sprite, with this guid.
#[must_use]
pub fn sprite_meta(guid: &str) -> String {
    include_str!("meta.txt").replacen("${guid}", guid, 1)
}

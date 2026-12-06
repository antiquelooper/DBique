//! Installed font families, for the font picker in Settings > Appearance.

/// Family names of the installed fonts, sorted case-insensitively, without duplicates.
/// Reads every font file's name table, so callers run it off the async runtime.
pub fn installed_families() -> Vec<String> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut names: Vec<String> = db
        .faces()
        // The first family name is the English one, which CSS matches on every platform.
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        // Windows registers vertical CJK variants as "@Font"; they are not for horizontal text.
        .filter(|name| !name.starts_with('@'))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

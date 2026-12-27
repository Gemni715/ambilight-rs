//! Device catalog (module 88632) — embedded JSON with 109 entries.
//!
//! Each entry: `{id, name, corporation, whiteColor, monitorSizes?}` where
//! `monitorSizes` maps `"24"|"27"|"32"|"34"` to
//! `{horizontalLamps, verticalLamps}`.

use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

pub static CATALOG_JSON: &str = include_str!("catalog.json");

#[derive(Clone, Debug, Deserialize)]
pub struct MonitorSize {
    #[serde(rename = "horizontalLamps")]
    pub horizontal_lamps: i32,
    #[serde(rename = "verticalLamps")]
    pub vertical_lamps: i32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub corporation: String,
    #[serde(rename = "whiteColor")]
    pub white_color: bool,
    #[serde(rename = "monitorSizes", default)]
    pub monitor_sizes: Option<HashMap<String, MonitorSize>>,
}

fn catalog() -> &'static [CatalogEntry] {
    static C: OnceLock<Vec<CatalogEntry>> = OnceLock::new();
    C.get_or_init(|| {
        serde_json::from_str(CATALOG_JSON).expect("catalog.json must be valid JSON")
    })
}

/// `d.find((e) => e.id === id)` — module 90337 catalog lookup.
pub fn find(id: &str) -> Option<&'static CatalogEntry> {
    catalog().iter().find(|e| e.id == id)
}

pub fn len() -> usize {
    catalog().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loads() {
        assert!(len() >= 100);
    }

    #[test]
    fn known_ids_resolve() {
        assert!(find("040404").is_some());
        assert!(find("888888").is_some());
        assert!(find("000002").is_some());
        // NOTE: the default-device id "999999" is NOT in the catalog
        // (verified against the extracted catalog.json).
        assert!(find("999999").is_none());
        assert!(find("nonexistent").is_none());
    }
}
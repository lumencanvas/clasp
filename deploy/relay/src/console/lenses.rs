//! The lenses the relay loaded, for the console's Automations page.

use crate::config::RelayConfig;

/// The lenses file `config` names, as the console shows it: each lens's
/// pattern, module and the names of its settings (not their values).
pub(super) fn lenses(config: &RelayConfig) -> Vec<clasp_console::Lens> {
    let Some(path) = &config.lenses else {
        return Vec::new();
    };
    // The relay read this file at start and refused to start if it was
    // bad, so a failure here only leaves the list empty.
    let entries: Vec<crate::lens::LensConfigEntry> = match std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
    {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!("console: could not read {} again: {e}", path.display());
            return Vec::new();
        }
    };
    entries
        .into_iter()
        .map(|entry| clasp_console::Lens {
            pattern: entry.address,
            module: entry.wasm.display().to_string(),
            settings: match entry.params {
                Some(serde_json::Value::Object(map)) => map.keys().cloned().collect(),
                _ => Vec::new(),
            },
        })
        .collect()
}

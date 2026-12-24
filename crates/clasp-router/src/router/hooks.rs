//! Application hooks on the write path: validation and transforms.

use crate::{session::Session, state::RouterState};

/// Application-specific write validation callback.
///
/// Called after scope checks but before `state.apply_set()` for SET operations,
/// and before broadcast for PUBLISH operations. Allows the application to enforce
/// semantic authorization rules (e.g., "only room creators can modify admin paths").
pub trait WriteValidator: Send + Sync {
    /// Validate a write operation.
    ///
    /// - `address`: the CLASP address being written to
    /// - `value`: the value being written
    /// - `session`: the session performing the write
    /// - `state`: the current router state (for looking up existing values)
    ///
    /// Returns `Ok(())` to allow the write, or `Err(message)` to reject it.
    fn validate_write(
        &self,
        address: &str,
        value: &clasp_core::Value,
        session: &Session,
        state: &RouterState,
    ) -> std::result::Result<(), String>;
}

/// Signal transform applied to SET values before storage.
///
/// Transforms are matched by address pattern and applied in order.
/// Used by LensVM to run WASM transforms on the router's hot path.
pub trait SignalTransform: Send + Sync {
    /// Transform a value for the given address. Return None to pass through unchanged.
    fn transform(&self, address: &str, value: &clasp_core::Value) -> Option<clasp_core::Value>;
}

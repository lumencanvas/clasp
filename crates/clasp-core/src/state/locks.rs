//! Releasing a param's lock without writing the param, for a holder that
//! is gone.

use super::{param_bytes, StateStore};

impl StateStore {
    /// Release the lock `holder` holds on the param at `address`, leaving
    /// its value and revision as they are. Returns whether there was such a
    /// lock.
    pub fn release_lock(&mut self, address: &str, holder: &str) -> bool {
        let Some(param) = self.params.get_mut(address) else {
            return false;
        };
        if param.lock_holder.as_deref() != Some(holder) {
            return false;
        }
        let before = param_bytes(address, param);
        param.lock_holder = None;
        let after = param_bytes(address, param);
        self.usage.resize(address, before, after);
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::state::{StateStore, StateStoreConfig};
    use crate::Value;

    #[test]
    fn only_the_holders_lock_is_released_and_nothing_else_changes() {
        let mut store = StateStore::with_config(StateStoreConfig::default());
        let revision = store
            .set("/a", Value::Int(1), "holder", None, true, false, None)
            .unwrap();
        let bytes = store.bytes();

        assert!(!store.release_lock("/a", "other"));
        assert!(!store.release_lock("/missing", "holder"));
        assert!(store.release_lock("/a", "holder"));
        assert!(!store.release_lock("/a", "holder"), "released once");

        let param = store.get("/a").unwrap();
        assert_eq!(param.lock_holder, None);
        assert_eq!(param.value, Value::Int(1));
        assert_eq!(param.revision, revision);
        assert_eq!(store.bytes(), bytes - "holder".len());
        store
            .set("/a", Value::Int(2), "other", None, false, false, None)
            .unwrap();
    }
}

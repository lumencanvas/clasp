//! Choosing params by a test of each, and removing one only if it still
//! passes a test, for a caller that decides between the two without holding
//! the store.

use std::sync::Arc;

use super::{ParamState, StateStore};

impl StateStore {
    /// The addresses of the params `pick` accepts.
    pub fn select(&self, mut pick: impl FnMut(&ParamState) -> bool) -> Vec<Arc<str>> {
        self.params
            .iter()
            .filter(|(_, param)| pick(param))
            .map(|(address, _)| Arc::clone(address))
            .collect()
    }

    /// Remove the param at `address` if `test` accepts it, as
    /// [`remove`](Self::remove) does. Returns whether it was removed.
    pub fn remove_if(&mut self, address: &str, test: impl FnOnce(&ParamState) -> bool) -> bool {
        match self.params.get(address) {
            Some(param) if test(param) => self.remove(address).is_some(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::state::{StateStore, StateStoreConfig};
    use crate::Value;

    fn store(addresses: &[&str]) -> StateStore {
        let mut store = StateStore::with_config(StateStoreConfig::default());
        for address in addresses {
            store
                .set(address, Value::Int(1), "w", None, false, false, None)
                .unwrap();
        }
        store
    }

    #[test]
    fn select_returns_what_the_test_accepts() {
        let mut store = store(&["/a", "/b"]);
        store
            .set("/b", Value::Int(2), "w", None, false, false, None)
            .unwrap();
        let picked = store.select(|param| param.value == Value::Int(2));
        assert_eq!(picked.len(), 1);
        assert_eq!(&*picked[0], "/b");
    }

    #[test]
    fn remove_if_removes_only_what_passes_and_frees_its_bytes() {
        let mut store = store(&["/a", "/b"]);
        assert!(!store.remove_if("/a", |_| false));
        assert!(!store.remove_if("/missing", |_| true));
        assert!(store.remove_if("/a", |_| true));
        assert!(store.get("/a").is_none());
        assert!(store.remove_if("/b", |_| true));
        assert_eq!(store.bytes(), 0);
    }
}

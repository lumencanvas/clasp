//! Showing a bridge without its secrets, and taking an edit of it back.
//!
//! A host shows each secret option (a password, a token) as [`kept`]: the
//! value is not sent. An edit that still has the marker keeps the value the
//! host has; one with a new value replaces it; leaving the option out
//! removes it.

use crate::hosted::{is_secret_option, HostedBridge};
use serde_json::{json, Value};

/// What a secret option shows as.
pub fn kept() -> Value {
    json!({ "kept": true })
}

fn is_kept(value: &Value) -> bool {
    *value == kept()
}

impl HostedBridge {
    /// A copy with each secret option shown as [`kept`].
    pub fn redacted(&self) -> HostedBridge {
        let mut copy = self.clone();
        for (key, value) in copy.options.iter_mut() {
            if is_secret_option(key) && !value.is_null() {
                *value = kept();
            }
        }
        copy
    }

    /// Put back the secrets an edit kept, from `old`, the bridge as the
    /// host has it. An error names a kept option `old` has no value for.
    pub fn keep_secrets_from(&mut self, old: Option<&HostedBridge>) -> Result<(), String> {
        for (key, value) in self.options.iter_mut() {
            if !is_kept(value) {
                continue;
            }
            match old.and_then(|o| o.options.get(key)) {
                Some(was) if is_secret_option(key) => *value = was.clone(),
                _ => return Err(format!("{}: give a value for {key}", self.id)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_hidden_and_kept_through_an_edit() {
        let old: HostedBridge = serde_json::from_value(json!({
            "id": "broker", "protocol": "mqtt",
            "options": {"username": "u", "password": "p"}
        }))
        .unwrap();
        let shown = old.redacted();
        assert_eq!(shown.options["password"], kept());
        assert_eq!(shown.options["username"], "u");

        let mut edit = shown.clone();
        edit.options.insert("username".into(), json!("v"));
        edit.keep_secrets_from(Some(&old)).unwrap();
        assert_eq!(edit.options["password"], "p");
        assert_eq!(edit.options["username"], "v");

        let mut new = shown.clone();
        new.id = "other".into();
        assert!(
            new.keep_secrets_from(None).is_err(),
            "nothing to keep for a new bridge"
        );

        // A marker on an option that is not secret is not taken from old.
        let mut odd = shown;
        odd.options.insert("username".into(), kept());
        assert!(odd.keep_secrets_from(Some(&old)).is_err());
    }
}

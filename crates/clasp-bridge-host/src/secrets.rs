//! Showing a bridge without its secrets, and taking an edit of it back.
//!
//! A host shows each secret option (a password, a token) as [`kept`]: the
//! value is not sent. An edit that still has the marker keeps the value the
//! host has; one with a new value replaces it; leaving the option out
//! removes it. A secret is kept only for the place it was given for: an
//! edit that changes the protocol, the address or the output must give it
//! again, or anyone who may edit a bridge could point it at a machine of
//! their own and have the host send the password there.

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
        let same_place = old.is_some_and(|o| {
            o.protocol == self.protocol
                && o.address().ok() == self.address().ok()
                && o.output.as_deref().map(str::trim) == self.output.as_deref().map(str::trim)
        });
        let id = self.id.clone();
        for (key, value) in self.options.iter_mut() {
            if !is_kept(value) {
                continue;
            }
            match old.and_then(|o| o.options.get(key)) {
                Some(_) if is_secret_option(key) && !same_place => {
                    return Err(format!(
                        "{id}: its protocol, address or output changed, so give {key} again"
                    ))
                }
                Some(was) if is_secret_option(key) => *value = was.clone(),
                _ => return Err(format!("{id}: give a value for {key}")),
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

        // Pointed elsewhere, the password is not kept.
        for change in [
            json!({"addr": "evil.example:1883"}),
            json!({"protocol": "sparkplug"}),
            json!({"output": "evil.example:9000"}),
        ] {
            let mut moved = serde_json::to_value(&shown).unwrap();
            for (k, v) in change.as_object().unwrap() {
                moved[k] = v.clone();
            }
            let mut moved: HostedBridge = serde_json::from_value(moved).unwrap();
            let why = moved.keep_secrets_from(Some(&old)).unwrap_err();
            assert!(why.contains("give password again"), "{why}");
        }
        // The default address given in full is the same place.
        let mut same = shown.clone();
        same.addr = old.address().ok();
        same.keep_secrets_from(Some(&old)).unwrap();

        // A marker on an option that is not secret is not taken from old.
        let mut odd = shown;
        odd.options.insert("username".into(), kept());
        assert!(odd.keep_secrets_from(Some(&old)).is_err());
    }
}

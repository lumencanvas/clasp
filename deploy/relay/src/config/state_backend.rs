//! Where the relay keeps parameter state (`--state-backend`).

/// Check `--state-backend` and what it needs. `nats` is whether
/// `--nats-url` is set, `persist` whether `--persist` is.
pub(crate) fn check(backend: &str, nats: bool, persist: bool) -> Result<(), String> {
    match backend {
        "memory" | "defra" => Ok(()),
        "kv" if !nats => Err("--state-backend kv keeps params in NATS: it needs --nats-url".into()),
        // A pod's snapshot would only bring back values older than the
        // buckets', or ones the buckets have already expired.
        "kv" if persist => Err(
            "--state-backend kv keeps params in NATS, which already outlive the relay: \
             drop --persist"
                .into(),
        ),
        "kv" => Ok(()),
        other => Err(format!(
            "Unknown --state-backend '{}': expected 'memory', 'defra' or 'kv'",
            other
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_needs_nats_and_unknown_backends_are_refused() {
        assert!(check("memory", false, false).is_ok());
        assert!(check("defra", false, false).is_ok());
        assert!(check("kv", true, false).is_ok());
        assert!(check("kv", false, false)
            .unwrap_err()
            .contains("--nats-url"));
        assert!(check("redis", true, false).unwrap_err().contains("Unknown"));
    }

    #[test]
    fn kv_refuses_a_snapshot_file() {
        assert!(check("memory", true, true).is_ok());
        assert!(check("kv", true, true).unwrap_err().contains("--persist"));
    }
}

//! Where the relay keeps parameter state (`--state-backend`).

/// Check `--state-backend` and what it needs. `nats` is whether
/// `--nats-url` is set.
pub(crate) fn check(backend: &str, nats: bool) -> Result<(), String> {
    match backend {
        "memory" | "defra" => Ok(()),
        "kv" if nats => Ok(()),
        "kv" => Err("--state-backend kv keeps params in NATS: it needs --nats-url".into()),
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
        assert!(check("memory", false).is_ok());
        assert!(check("defra", false).is_ok());
        assert!(check("kv", true).is_ok());
        assert!(check("kv", false).unwrap_err().contains("--nats-url"));
        assert!(check("redis", true).unwrap_err().contains("Unknown"));
    }
}

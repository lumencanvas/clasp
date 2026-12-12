//! CPSK token generation, file management, and shared validator wrapper.
//!
//! Provides [`SharedValidator`] so the same `CpskValidator` instance can be
//! used by both the router (token validation) and the auth HTTP API (token
//! registration). Also includes [`write_secret_file`] for safe credential I/O.

use clasp_core::security::{CpskValidator, TokenValidator, ValidationResult};
use std::sync::Arc;

/// Write a file containing sensitive data with restrictive permissions.
///
/// On Unix, the file is created with mode 0o600 from the start (via OpenOptions),
/// avoiding the TOCTOU window where `write()` + `set_permissions()` could briefly
/// expose the file with default permissions.
/// See pentest ADM-06: Admin Token File Exposure
pub fn write_secret_file(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(data)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)?;
        tracing::warn!(
            "Non-Unix platform: file {} may not have restrictive permissions",
            path.display()
        );
    }
    Ok(())
}

/// Wrapper to share a validator (by default the CpskValidator) between the
/// router and other parts of the relay, such as the auth module. All hold
/// an Arc to the same instance.
pub struct SharedValidator<V: ?Sized = CpskValidator>(pub Arc<V>);

impl<V: TokenValidator + ?Sized + 'static> TokenValidator for SharedValidator<V> {
    fn validate(&self, token: &str) -> ValidationResult {
        self.0.validate(token)
    }
    fn name(&self) -> &str {
        self.0.name()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Drop the tokens that have expired, so an auth port that issues a token
/// per login does not grow without bound. Returns how many went.
pub fn prune_expired(validator: &CpskValidator) -> usize {
    validator
        .list_tokens()
        .into_iter()
        .filter(|token| matches!(validator.validate(token), ValidationResult::Expired))
        .filter(|token| validator.revoke(token))
        .count()
}

/// Run [`prune_expired`] every `every` until the runtime stops.
pub fn spawn_pruner(validator: Arc<CpskValidator>, every: std::time::Duration) {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(every);
        ticks.tick().await;
        loop {
            ticks.tick().await;
            let pruned = prune_expired(&validator);
            if pruned > 0 {
                tracing::debug!("Pruned {} expired CPSK token(s)", pruned);
            }
        }
    });
}

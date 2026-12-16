//! The param journal: opened, attached to the router, replayed into its
//! state and kept trimmed.

use std::sync::Arc;

use anyhow::{Context, Result};
use clasp_router::Router;

use crate::config::RelayConfig;

/// A journal the admin API can query.
pub(super) type Journal = Option<Arc<dyn clasp_journal::Journal>>;

/// Open the journal `config` names, if any, attach it to `router`, recover
/// the params it holds and start its retention. Returns the journal too,
/// for the admin API.
pub(super) async fn attach(router: Router, config: &RelayConfig) -> Result<(Router, Journal)> {
    let journal = open(config).await?;
    let router = match journal {
        Some(ref journal) => router.with_journal(Arc::clone(journal)),
        None => router,
    };
    if journal.is_some() {
        recover(&router, config).await;
    }
    Ok((router, journal))
}

async fn open(config: &RelayConfig) -> Result<Journal> {
    if let Some(ref path) = config.journal {
        if config.journal_backend == "defra" {
            #[cfg(feature = "defra")]
            {
                let defra_url = config
                    .defra_url
                    .as_deref()
                    .unwrap_or("http://localhost:9181");
                let journal = clasp_journal_defra::DefraJournal::new(defra_url)
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!("Failed to connect to DefraDB at {}: {}", defra_url, e)
                    })?;
                tracing::info!("Journal: DefraDB at {}", defra_url);
                return Ok(Some(Arc::new(journal)));
            }
            #[cfg(not(feature = "defra"))]
            {
                anyhow::bail!(
                    "DefraDB journal backend requires the 'defra' feature. Rebuild with --features defra"
                );
            }
        }
        let journal = clasp_journal::SqliteJournal::new(
            path.to_str()
                .context("--journal path must be valid UTF-8")?,
        )
        .map_err(|e| {
            anyhow::anyhow!("Failed to open journal database {}: {}", path.display(), e)
        })?;
        tracing::info!("Journal: SQLite at {}", path.display());
        Ok(Some(Arc::new(journal)))
    } else if config.journal_memory {
        let journal = clasp_journal::SqliteJournal::in_memory()
            .map_err(|e| anyhow::anyhow!("Failed to create in-memory journal: {}", e))?;
        tracing::info!("Journal: in-memory");
        Ok(Some(Arc::new(journal)))
    } else {
        Ok(None)
    }
}

/// Recover state from the journal (after it is attached, before serving),
/// then trim the SQLite and in-memory journals in the background.
async fn recover(router: &Router, config: &RelayConfig) {
    match router.state().recover_from_journal().await {
        Ok(count) => {
            if count > 0 {
                tracing::info!("Recovered {} params from journal", count);
            }
        }
        Err(e) => tracing::warn!("Journal recovery failed: {}", e),
    }
    let in_memory = config.journal.is_none();
    let defra = config.journal_backend == "defra" && !in_memory;
    if let Some(keep) = config.journal_retention.keep(in_memory).filter(|_| !defra) {
        crate::journal_retention::spawn(router.shared_state(), keep);
    }
}

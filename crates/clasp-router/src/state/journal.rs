//! Restoring params from the journal, and saving the snapshot it starts from.

use super::RouterState;

/// Entries read from the journal at a time while recovering.
const RECOVERY_PAGE: u32 = 1000;

impl RouterState {
    /// Restore params from the journal: its last snapshot, then every SET
    /// journaled since, oldest first.
    ///
    /// Each write is applied at the revision it was journaled with, and only
    /// over an older one, so the newest write to each address wins whatever
    /// the order and however often a write appears, and the restored
    /// revisions are the ones clients last saw. Returns the number of
    /// snapshot params and SET entries applied.
    pub async fn recover_from_journal(&self) -> std::result::Result<usize, String> {
        let journal = self
            .journal()
            .ok_or_else(|| "No journal configured".to_string())?;

        let mut recovered = 0;
        if let Some(snapshots) = journal.load_snapshot().await.map_err(|e| e.to_string())? {
            for snap in snapshots {
                if self.apply_remote(
                    &snap.address,
                    snap.value,
                    snap.revision,
                    None,
                    &snap.writer,
                    None,
                ) {
                    recovered += 1;
                }
            }
            tracing::info!("Recovered {} params from journal snapshot", recovered);
        }

        let mut after = 0;
        let mut sets = 0;
        loop {
            let page = journal
                .since(after, Some(RECOVERY_PAGE))
                .await
                .map_err(|e| e.to_string())?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            let full = page.len() == RECOVERY_PAGE as usize;
            for entry in page {
                // 0x21 is SET. PUBLISH entries hold no state.
                let (0x21, Some(revision)) = (entry.msg_type, entry.revision) else {
                    continue;
                };
                sets += 1;
                if self.apply_remote(
                    &entry.address,
                    entry.value,
                    revision,
                    None,
                    &entry.author,
                    None,
                ) {
                    recovered += 1;
                }
            }
            if !full {
                break;
            }
        }
        tracing::info!("Replayed {} journaled SETs", sets);

        Ok(recovered)
    }

    /// Keep at most about `keep` entries in the journal.
    ///
    /// When it holds more, the current params are saved as its snapshot
    /// first, so recovery loses nothing, then every entry but the newest
    /// `keep` is removed. REPLAY can no longer return the removed entries.
    /// Returns the number removed.
    pub async fn compact_journal(&self, keep: u64) -> std::result::Result<u64, String> {
        let journal = self
            .journal()
            .ok_or_else(|| "No journal configured".to_string())?;
        if journal.len().await.map_err(|e| e.to_string())? as u64 <= keep {
            return Ok(0);
        }
        // Every entry up to `latest` was applied to the params before it was
        // queued, so the snapshot taken after reading it covers them all.
        let latest = journal.latest_seq().await.map_err(|e| e.to_string())?;
        self.save_snapshot().await?;
        journal
            .compact(latest.saturating_sub(keep) + 1)
            .await
            .map_err(|e| e.to_string())
    }

    /// Journal entries dropped because the journal fell more than
    /// [`JOURNAL_QUEUE_BYTES`](super::JOURNAL_QUEUE_BYTES) behind.
    pub fn journal_dropped(&self) -> u64 {
        self.journal.as_ref().map_or(0, |handle| handle.dropped())
    }

    /// Save the current params as the journal's snapshot.
    pub async fn save_snapshot(&self) -> std::result::Result<u64, String> {
        let journal = self
            .journal()
            .ok_or_else(|| "No journal configured".to_string())?;

        let snapshots: Vec<clasp_journal::ParamSnapshot> = self
            .get_matching("**")
            .into_iter()
            .map(|(address, state)| clasp_journal::ParamSnapshot {
                address,
                value: state.value,
                revision: state.revision,
                writer: state.writer,
                timestamp: state.timestamp,
            })
            .collect();

        journal
            .snapshot(&snapshots)
            .await
            .map_err(|e| e.to_string())
    }
}

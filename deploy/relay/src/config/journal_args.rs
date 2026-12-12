//! Journal retention flags.

use clap::Args;

/// How much history the journal keeps.
#[derive(Args, Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalRetentionArgs {
    /// Most entries the journal keeps (0 = no limit). Default: 1000000 with
    /// --journal, 100000 with --journal-memory. Past it, the current params
    /// are saved as the journal's snapshot, so a restart still restores
    /// them, and the oldest entries are removed; REPLAY no longer returns
    /// those. Checked every 5 seconds. Not applied to the defra backend.
    #[arg(long = "journal-max-entries")]
    pub max_entries: Option<u64>,
}

impl JournalRetentionArgs {
    /// The entries to keep, or `None` for no limit. `in_memory` is true for
    /// a --journal-memory journal.
    pub fn keep(&self, in_memory: bool) -> Option<u64> {
        match self.max_entries {
            Some(0) => None,
            Some(max) => Some(max),
            None if in_memory => Some(100_000),
            None => Some(1_000_000),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_depend_on_the_backend_and_zero_means_no_limit() {
        let default = JournalRetentionArgs::default();
        assert_eq!(default.keep(false), Some(1_000_000));
        assert_eq!(default.keep(true), Some(100_000));
        let set = |max| JournalRetentionArgs {
            max_entries: Some(max),
        };
        assert_eq!(set(50).keep(true), Some(50));
        assert_eq!(set(0).keep(false), None);
    }
}

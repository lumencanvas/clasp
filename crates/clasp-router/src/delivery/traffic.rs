//! How many frames a connection has sent the router and been sent, for the
//! console's client list. Two relaxed counters on the outbox: one add per
//! frame, nothing else on the delivery path.

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub(crate) struct Traffic {
    frames_in: AtomicU64,
    frames_out: AtomicU64,
}

impl Traffic {
    pub(crate) fn received(&self) {
        self.frames_in.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn sent(&self) {
        self.frames_out.fetch_add(1, Ordering::Relaxed);
    }

    /// Frames received and frames sent so far.
    pub(crate) fn totals(&self) -> (u64, u64) {
        (
            self.frames_in.load(Ordering::Relaxed),
            self.frames_out.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_way_on_its_own() {
        let t = Traffic::default();
        t.received();
        t.received();
        t.sent();
        assert_eq!(t.totals(), (2, 1));
    }
}

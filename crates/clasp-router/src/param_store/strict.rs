//! Strict params (plan C4). A write to an address under a strict pattern is
//! decided against its entry in the param buckets, not against this pod's
//! memory: the expected revision and the lock are checked against the
//! stored value, the revision is minted over the stored one, and the write
//! lands only if the entry has not changed since it was read (a
//! compare-and-set on its sequence), else it is decided again. So two pods
//! can never both pass the same expected revision, a lock taken on one pod
//! keeps every other pod's writers out, and revisions of the address rise
//! across the cluster.
//!
//! A lock lives in the entry with a lease: it lapses [`LOCK_LEASE`] after
//! it was taken or last renewed, so a pod that dies does not hold it for
//! ever. Lease times are wall clock, so pods need synchronized clocks, as
//! cluster revisions already do.
//!
//! The price is a bucket read and a write before the SET is answered, and
//! a refusal (ERROR 501) when the buckets do not answer: a strict write
//! never falls back to this pod's memory. Every pod must have the same
//! strict patterns.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use clasp_bus::{KvLock, KvValue};
use clasp_core::state::UpdateError;
use clasp_core::{codec, Message, SetMessage};

use super::ParamStore;
use crate::session::SessionId;

/// How long a strict lock lasts unless its holder's pod renews it.
pub(crate) const LOCK_LEASE: Duration = Duration::from_secs(30);

/// Longest a strict write may take, reads, writes and retries together.
const STRICT_TIMEOUT: Duration = Duration::from_secs(2);

/// Tries before a write that keeps losing races to other writers gives up.
const ATTEMPTS: usize = 10;

/// Why a strict write was not stored.
#[derive(Debug)]
pub(crate) enum StrictRefusal {
    /// The stored value refuses it: a revision mismatch or another
    /// session's lock.
    Update(UpdateError),
    /// The buckets did not decide it: NATS is down, slow, or every try lost
    /// a race.
    Unavailable(String),
}

/// What a strict write stores, given what the entry holds: the revision it
/// gets and the lock it leaves, or why it is refused. `mint` gives the next
/// revision over a stored one.
pub(super) fn decide(
    stored: Option<&KvValue>,
    set: &SetMessage,
    writer: &str,
    now_ms: u64,
    mint: impl Fn(u64) -> u64,
) -> Result<(u64, Option<KvLock>), UpdateError> {
    let current = stored.map_or(0, |value| value.revision);
    let held = stored
        .and_then(|value| value.lock.as_ref())
        .filter(|lock| lock.until_ms > now_ms);
    if let Some(lock) = held {
        if lock.holder != writer {
            return Err(UpdateError::LockHeld {
                holder: lock.holder.clone(),
            });
        }
    }
    if let Some(expected) = set.revision {
        if expected != current {
            return Err(UpdateError::RevisionConflict {
                expected,
                actual: current,
            });
        }
    }
    let lock = if set.lock {
        Some(KvLock {
            holder: writer.to_string(),
            until_ms: now_ms.saturating_add(LOCK_LEASE.as_millis() as u64),
        })
    } else if set.unlock {
        None
    } else {
        held.cloned()
    };
    Ok((mint(current), lock))
}

/// Milliseconds since the Unix epoch, for lock leases.
pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl ParamStore {
    /// Whether writes to `address` are strict.
    pub(crate) fn is_strict(&self, address: &str) -> bool {
        self.strict.iter().any(|pattern| pattern.matches(address))
    }

    /// Store `set` from `writer` in the buckets by compare-and-set (see the
    /// module docs), then apply it here and deliver it to this pod's
    /// subscribers. The revision it got and the SET as stored, for the bus.
    pub(crate) async fn write_strict(
        &self,
        set: &SetMessage,
        writer: &SessionId,
    ) -> Result<(u64, Bytes), StrictRefusal> {
        if self
            .interest
            .upgrade()
            .is_some_and(|interest| !interest.connected())
        {
            crate::telemetry::param_kv("strict", "unavailable");
            return Err(StrictRefusal::Unavailable("not connected to NATS".into()));
        }
        let outcome = tokio::time::timeout(STRICT_TIMEOUT, self.try_strict(set, writer))
            .await
            .unwrap_or_else(|_| Err(StrictRefusal::Unavailable("timed out".into())));
        crate::telemetry::param_kv(
            "strict",
            match &outcome {
                Ok(_) => "stored",
                Err(StrictRefusal::Update(_)) => "refused",
                Err(StrictRefusal::Unavailable(_)) => "unavailable",
            },
        );
        let (stamped, frame) = outcome?;
        self.deliverer
            .write_decided(&stamped, &frame, writer, &self.pod_id);
        Ok((stamped.revision.unwrap_or_default(), frame))
    }

    /// The SET as stored and its frame.
    async fn try_strict(
        &self,
        set: &SetMessage,
        writer: &str,
    ) -> Result<(SetMessage, Bytes), StrictRefusal> {
        let unavailable = |e: clasp_bus::BusError| StrictRefusal::Unavailable(e.to_string());
        let ttl = self.ttl_for(set);
        for _ in 0..ATTEMPTS {
            let entry = self.kv.entry(&set.address).await.map_err(unavailable)?;
            let (revision, lock) = decide(entry.value.as_ref(), set, writer, now_ms(), |at| {
                self.revisions.mint(at)
            })
            .map_err(StrictRefusal::Update)?;
            let stamped = SetMessage {
                revision: Some(revision),
                ..set.clone()
            };
            let frame = codec::encode(&Message::Set(stamped.clone()))
                .map_err(|e| StrictRefusal::Unavailable(e.to_string()))?;
            let value = KvValue {
                revision,
                origin: self.pod_id.clone(),
                frame: frame.clone(),
                lock,
            };
            if self
                .kv
                .put_at(&set.address, &value, entry.sequence, ttl)
                .await
                .map_err(unavailable)?
            {
                return Ok((stamped, frame));
            }
        }
        Err(StrictRefusal::Unavailable(format!(
            "lost {ATTEMPTS} races in a row"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::Value;

    const NOW: u64 = 1_000_000;

    fn set(revision: Option<u64>, lock: bool, unlock: bool) -> SetMessage {
        SetMessage {
            address: "/a".into(),
            value: Value::Int(1),
            revision,
            lock,
            unlock,
            ttl: None,
        }
    }

    fn stored(revision: u64, lock: Option<(&str, u64)>) -> KvValue {
        KvValue {
            revision,
            origin: "pod".into(),
            frame: Bytes::new(),
            lock: lock.map(|(holder, until_ms)| KvLock {
                holder: holder.into(),
                until_ms,
            }),
        }
    }

    fn next(at: u64) -> u64 {
        at + 1
    }

    #[test]
    fn a_write_mints_over_the_stored_revision() {
        assert_eq!(
            decide(None, &set(None, false, false), "s", NOW, next).unwrap(),
            (1, None)
        );
        let at_7 = stored(7, None);
        assert_eq!(
            decide(Some(&at_7), &set(None, false, false), "s", NOW, next).unwrap(),
            (8, None)
        );
    }

    #[test]
    fn the_expected_revision_is_the_stored_one() {
        let at_7 = stored(7, None);
        assert!(decide(Some(&at_7), &set(Some(7), false, false), "s", NOW, next).is_ok());
        assert!(matches!(
            decide(Some(&at_7), &set(Some(6), false, false), "s", NOW, next),
            Err(UpdateError::RevisionConflict {
                expected: 6,
                actual: 7
            })
        ));
        // Nothing stored is revision 0.
        assert!(decide(None, &set(Some(0), false, false), "s", NOW, next).is_ok());
        assert!(decide(None, &set(Some(3), false, false), "s", NOW, next).is_err());
    }

    #[test]
    fn a_live_lock_keeps_out_everyone_but_its_holder() {
        let locked = stored(7, Some(("holder", NOW + 1)));
        for other in [
            set(None, false, false),
            set(None, false, true),
            set(None, true, false),
        ] {
            assert!(matches!(
                decide(Some(&locked), &other, "other", NOW, next),
                Err(UpdateError::LockHeld { .. })
            ));
        }
        // The holder keeps it while writing, and lets it go on unlock.
        let (_, kept) =
            decide(Some(&locked), &set(None, false, false), "holder", NOW, next).unwrap();
        assert_eq!(kept, locked.lock);
        let (_, released) =
            decide(Some(&locked), &set(None, false, true), "holder", NOW, next).unwrap();
        assert_eq!(released, None);
    }

    #[test]
    fn a_lock_is_leased_and_a_lapsed_one_is_gone() {
        let (_, lock) = decide(None, &set(None, true, false), "s", NOW, next).unwrap();
        let lock = lock.unwrap();
        assert_eq!(lock.holder, "s");
        assert_eq!(lock.until_ms, NOW + LOCK_LEASE.as_millis() as u64);

        let lapsed = stored(7, Some(("holder", NOW)));
        let (_, left) =
            decide(Some(&lapsed), &set(None, false, false), "other", NOW, next).unwrap();
        assert_eq!(left, None, "a lapsed lock is not carried on");
        let (_, taken) =
            decide(Some(&lapsed), &set(None, true, false), "other", NOW, next).unwrap();
        assert_eq!(taken.unwrap().holder, "other");
    }
}

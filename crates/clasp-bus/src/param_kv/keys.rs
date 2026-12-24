//! Where a param lives in the key-value buckets, and how its value is laid
//! out there.
//!
//! A key is the address's bus subject (see [`crate::subject`]) without the
//! subject root, with the `%` escape written as `=`: a KV key may hold
//! `[-/_=.A-Za-z0-9]` only, and the escaped tokens hold `[-_%A-Za-z0-9]`, so
//! the swap keeps every key valid and the mapping reversible. A held bus
//! subject such as `clasp.room.>` becomes the key filter `room.>` the same
//! way.
//!
//! Params are spread over [`KV_BUCKETS`] buckets by a hash of the first
//! token, the namespace, so the params of one namespace share a bucket and a
//! read of `/room/**` touches one bucket. A filter whose first token is a
//! wildcard touches all of them.

use bytes::{BufMut, Bytes, BytesMut};
use clasp_core::address::Address;

use crate::subject::publish_subject;

/// How many buckets the params are spread over.
pub const KV_BUCKETS: usize = 16;

/// The format of an encoded [`KvValue`] without a lock.
///
/// A pod writes over a value it cannot decode (see
/// [`ParamKv::put_if_newer`](super::ParamKv::put_if_newer)), so during a
/// rolling upgrade an old pod would overwrite a newer pod's values. A later
/// format must keep `[version][revision u64 BE][origin_len u16 BE][origin]`
/// as its first fields, and old readers must be taught to compare those
/// before any pod writes the new version.
const VALUE_VERSION: u8 = 1;

/// The format of an encoded [`KvValue`] with a lock: format 1 with the lock
/// after the origin. Only strict writes store a lock.
const LOCKED_VALUE_VERSION: u8 = 2;

/// The KV key of a concrete address, or `None` for an address that does not
/// parse.
pub fn kv_key(address: &str) -> Option<String> {
    let address = Address::parse(address).ok()?;
    if address.segments().is_empty() {
        return None;
    }
    let subject = publish_subject("r", &address);
    Some(subject["r.".len()..].replace('%', "="))
}

/// The KV key filter for a bus subject held under `root`, such as
/// `clasp.room.>`, or `None` if the subject is not under `root`.
pub fn kv_filter(root: &str, subject: &str) -> Option<String> {
    let rest = subject.strip_prefix(root)?.strip_prefix('.')?;
    if rest.is_empty() {
        return None;
    }
    Some(rest.replace('%', "="))
}

/// The bucket a key or key filter's namespace lives in, or `None` when its
/// first token is a wildcard, so every bucket may hold matches.
pub fn bucket_of(key: &str) -> Option<usize> {
    let first = key.split('.').next().unwrap_or(key);
    if first == "*" || first == ">" {
        return None;
    }
    // FNV-1a: stable across builds and platforms, unlike the std hasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in first.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some((hash % KV_BUCKETS as u64) as usize)
}

/// The buckets a key filter can match in.
pub fn buckets_for(filter: &str) -> Vec<usize> {
    match bucket_of(filter) {
        Some(bucket) => vec![bucket],
        None => (0..KV_BUCKETS).collect(),
    }
}

/// One param as the buckets hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvValue {
    /// The revision its writer minted.
    pub revision: u64,
    /// The pod that minted the revision. With the revision it orders two
    /// values of one address: the higher pair wins.
    pub origin: String,
    /// The encoded SET frame, carrying the address, value, revision and TTL.
    pub frame: Bytes,
    /// The lock a strict write took on it, if any. Not part of the order.
    pub lock: Option<KvLock>,
}

/// A lock on a param, as a strict write stores it: held until `until_ms`
/// unless the holder renews or releases it first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvLock {
    /// The session holding it.
    pub holder: String,
    /// When the lease runs out, in milliseconds since the Unix epoch.
    pub until_ms: u64,
}

impl KvValue {
    /// Whether this value wins over `other` for the same address: a higher
    /// revision, or the same revision from a higher origin.
    pub fn is_newer_than(&self, other: &KvValue) -> bool {
        (self.revision, self.origin.as_str()) > (other.revision, other.origin.as_str())
    }

    /// `[version u8 = 1][revision u64 BE][origin_len u16 BE][origin][frame]`
    /// without a lock; with one, version 2 and
    /// `[holder_len u16 BE][holder][until_ms u64 BE]` before the frame.
    /// `None` if the origin or holder is longer than `u16::MAX` bytes.
    pub fn encode(&self) -> Option<Bytes> {
        let origin_len = u16::try_from(self.origin.len()).ok()?;
        let lock_len = self.lock.as_ref().map_or(0, |l| 2 + l.holder.len() + 8);
        let mut out =
            BytesMut::with_capacity(1 + 8 + 2 + self.origin.len() + lock_len + self.frame.len());
        out.put_u8(match self.lock {
            Some(_) => LOCKED_VALUE_VERSION,
            None => VALUE_VERSION,
        });
        out.put_u64(self.revision);
        out.put_u16(origin_len);
        out.put_slice(self.origin.as_bytes());
        if let Some(lock) = &self.lock {
            out.put_u16(u16::try_from(lock.holder.len()).ok()?);
            out.put_slice(lock.holder.as_bytes());
            out.put_u64(lock.until_ms);
        }
        out.put_slice(&self.frame);
        Some(out.freeze())
    }

    /// Reverse [`encode`](Self::encode). `None` for another version, a short
    /// buffer or an origin or holder that is not UTF-8.
    pub fn decode(bytes: &Bytes) -> Option<Self> {
        let locked = match bytes.first() {
            Some(&VALUE_VERSION) => false,
            Some(&LOCKED_VALUE_VERSION) => true,
            _ => return None,
        };
        let revision = u64::from_be_bytes(bytes.get(1..9)?.try_into().ok()?);
        let (origin, mut at) = text(bytes, 9)?;
        let lock = if locked {
            let (holder, end) = text(bytes, at)?;
            let until_ms = u64::from_be_bytes(bytes.get(end..end + 8)?.try_into().ok()?);
            at = end + 8;
            Some(KvLock { holder, until_ms })
        } else {
            None
        };
        Some(Self {
            revision,
            origin,
            frame: bytes.slice(at..),
            lock,
        })
    }
}

/// The UTF-8 text at `at`, after its `u16` big-endian length, and where it
/// ends.
fn text(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let len = usize::from(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let end = (at + 2).checked_add(len)?;
    let text = std::str::from_utf8(bytes.get(at + 2..end)?).ok()?;
    Some((text.to_string(), end))
}

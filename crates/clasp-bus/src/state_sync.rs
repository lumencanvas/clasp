//! Late-joiner state between pods: the request and reply subjects and their
//! envelopes.
//!
//! The bus follows interest, so a pod holds a Param only if one of its
//! clients was subscribed when it was written. When a pod starts to need a
//! subject it did not hold, it asks the other pods for the values under it:
//! it publishes a [`StateRequest`] on [`STATE_REQUEST_SUBJECT`], and every pod
//! that holds matching values answers on the requester's
//! [`state_reply_subject`] with one or more [`StateReply`] chunks. Each pod
//! also publishes a [`PodBeat`] on [`POD_BEAT_SUBJECT`] now and then, so the
//! others know which pods are alive.
//!
//! The subjects live under [`STATE_SUBJECT_ROOT`], a different first NATS
//! token from the address root `clasp` (as with the direct-delivery mailbox),
//! so no address subscription can capture them and no address maps into them.
//!
//! The envelopes are small hand-rolled binary formats. Decoding is bounds
//! checked and never panics, whatever the input.

use bytes::{BufMut, Bytes, BytesMut};

use crate::subject::encode_segment;

/// First NATS token of every state-sync subject.
pub const STATE_SUBJECT_ROOT: &str = "clasp-state";

/// The subject every pod listens on for state requests.
pub const STATE_REQUEST_SUBJECT: &str = "clasp-state.req";

/// The envelope wire version this build writes and accepts.
pub const STATE_SYNC_VERSION: u8 = 1;

/// The reply subject for `pod_id`: `clasp-state.reply.<encoded pod id>`.
///
/// Encoded like a mailbox subject, so a pod id with dots or wildcards stays
/// one literal token.
pub fn state_reply_subject(pod_id: &str) -> String {
    format!("{}.reply.{}", STATE_SUBJECT_ROOT, encode_segment(pod_id))
}

/// Whether `subject` is the state request subject.
pub fn is_state_request_subject(subject: &str) -> bool {
    subject == STATE_REQUEST_SUBJECT
}

/// Whether `subject` is a state reply subject: the reply prefix followed by
/// exactly one non-empty token.
pub fn is_state_reply_subject(subject: &str) -> bool {
    subject
        .strip_prefix(STATE_SUBJECT_ROOT)
        .and_then(|rest| rest.strip_prefix(".reply."))
        .is_some_and(|token| !token.is_empty() && !token.contains('.'))
}

/// The subject every pod publishes its [`PodBeat`] on.
pub const POD_BEAT_SUBJECT: &str = "clasp-state.alive";

/// Whether `subject` is the pod beat subject.
pub fn is_pod_beat_subject(subject: &str) -> bool {
    subject == POD_BEAT_SUBJECT
}

/// Whether `subject` is any state-sync subject: a request, a reply or a
/// beat.
pub fn is_state_sync_subject(subject: &str) -> bool {
    subject
        .strip_prefix(STATE_SUBJECT_ROOT)
        .is_some_and(|rest| rest.starts_with('.'))
}

/// Why a state-sync envelope could not be decoded.
#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateSyncError {
    /// The version byte is not one this build understands.
    #[error("unsupported state-sync envelope version {0}")]
    UnsupportedVersion(u8),
    /// The input ends before a field is complete.
    #[error("state-sync envelope is truncated")]
    Truncated,
    /// A string field is not valid UTF-8.
    #[error("state-sync envelope has a string that is not valid UTF-8")]
    InvalidUtf8,
}

/// A request for the Param values matching a CLASP pattern.
///
/// Wire format: `[version u8 = 1][pattern utf8]`. The requester is the
/// publishing pod, which the bus reports as the signal's origin, so it is not
/// repeated here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRequest {
    /// A CLASP address pattern, for example `/room/**`.
    pub pattern: String,
}

impl StateRequest {
    /// Encode to the wire format.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(1 + self.pattern.len());
        buf.put_u8(STATE_SYNC_VERSION);
        buf.put_slice(self.pattern.as_bytes());
        buf.freeze()
    }

    /// Decode from the wire format. Never panics.
    pub fn decode(bytes: &[u8]) -> Result<Self, StateSyncError> {
        let (&version, rest) = bytes.split_first().ok_or(StateSyncError::Truncated)?;
        if version != STATE_SYNC_VERSION {
            return Err(StateSyncError::UnsupportedVersion(version));
        }
        let pattern = std::str::from_utf8(rest)
            .map_err(|_| StateSyncError::InvalidUtf8)?
            .to_string();
        Ok(Self { pattern })
    }
}

/// A pod's liveness beat. A pod answers a state request only with the
/// values it minted and those of pods it has not heard from lately, so every
/// pod says now and then that it is alive, and says when it leaves.
///
/// Wire format: `[version u8 = 1][kind u8]`, kind 0 alive and 1 leaving. A
/// kind this build does not know reads as alive, so a kind added later
/// cannot make an older pod take a live one as gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PodBeat {
    /// The pod is alive.
    Alive,
    /// The pod is shutting down: take it as gone now.
    Leaving,
}

impl PodBeat {
    /// Encode to the wire format.
    pub fn encode(self) -> Bytes {
        let kind = match self {
            Self::Alive => 0,
            Self::Leaving => 1,
        };
        Bytes::copy_from_slice(&[STATE_SYNC_VERSION, kind])
    }

    /// Decode from the wire format. Never panics.
    pub fn decode(bytes: &[u8]) -> Result<Self, StateSyncError> {
        let (&version, rest) = bytes.split_first().ok_or(StateSyncError::Truncated)?;
        if version != STATE_SYNC_VERSION {
            return Err(StateSyncError::UnsupportedVersion(version));
        }
        match rest.first() {
            None => Err(StateSyncError::Truncated),
            Some(1) => Ok(Self::Leaving),
            Some(_) => Ok(Self::Alive),
        }
    }
}

/// One value in a [`StateReply`]: the pod that minted its revision, and the
/// value as an encoded CLASP frame (a SET carrying the revision).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateEntry {
    /// The pod id that minted the value's revision. Together with the
    /// revision it orders the value against what the requester holds.
    pub origin: String,
    /// An encoded CLASP frame for the value.
    pub frame: Bytes,
}

/// A chunk of values answering a [`StateRequest`].
///
/// Wire format: `[version u8 = 1]` then, per entry,
/// `[origin_len u16 BE][origin utf8][frame_len u32 BE][frame]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StateReply {
    pub entries: Vec<StateEntry>,
}

impl StateReply {
    /// The encoded size of `entry` in a reply.
    pub fn entry_len(entry: &StateEntry) -> usize {
        2 + entry.origin.len() + 4 + entry.frame.len()
    }

    /// Encode to the wire format. An entry whose origin is longer than
    /// `u16::MAX` bytes or whose frame is longer than `u32::MAX` bytes cannot
    /// be represented and is left out.
    pub fn encode(&self) -> Bytes {
        let len = 1 + self.entries.iter().map(Self::entry_len).sum::<usize>();
        let mut buf = BytesMut::with_capacity(len);
        buf.put_u8(STATE_SYNC_VERSION);
        for entry in &self.entries {
            let (Ok(origin_len), Ok(frame_len)) = (
                u16::try_from(entry.origin.len()),
                u32::try_from(entry.frame.len()),
            ) else {
                continue;
            };
            buf.put_u16(origin_len);
            buf.put_slice(entry.origin.as_bytes());
            buf.put_u32(frame_len);
            buf.put_slice(&entry.frame);
        }
        buf.freeze()
    }

    /// Decode from the wire format. Never panics: an unknown version, a
    /// truncated entry and an origin that is not UTF-8 are all errors.
    pub fn decode(bytes: &[u8]) -> Result<Self, StateSyncError> {
        let (&version, mut rest) = bytes.split_first().ok_or(StateSyncError::Truncated)?;
        if version != STATE_SYNC_VERSION {
            return Err(StateSyncError::UnsupportedVersion(version));
        }
        let mut entries = Vec::new();
        while !rest.is_empty() {
            let (origin_len, after) = take::<2>(rest)?;
            let (origin, after) = split(after, usize::from(u16::from_be_bytes(origin_len)))?;
            let (frame_len, after) = take::<4>(after)?;
            let frame_len = usize::try_from(u32::from_be_bytes(frame_len))
                .map_err(|_| StateSyncError::Truncated)?;
            let (frame, after) = split(after, frame_len)?;
            entries.push(StateEntry {
                origin: std::str::from_utf8(origin)
                    .map_err(|_| StateSyncError::InvalidUtf8)?
                    .to_string(),
                frame: Bytes::copy_from_slice(frame),
            });
            rest = after;
        }
        Ok(Self { entries })
    }
}

fn take<const N: usize>(bytes: &[u8]) -> Result<([u8; N], &[u8]), StateSyncError> {
    let (head, rest) = split(bytes, N)?;
    let mut out = [0u8; N];
    out.copy_from_slice(head);
    Ok((out, rest))
}

fn split(bytes: &[u8], at: usize) -> Result<(&[u8], &[u8]), StateSyncError> {
    if bytes.len() < at {
        return Err(StateSyncError::Truncated);
    }
    Ok(bytes.split_at(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subjects_sit_outside_the_address_root() {
        assert!(!STATE_REQUEST_SUBJECT.starts_with("clasp."));
        assert_eq!(state_reply_subject("pod-1"), "clasp-state.reply.pod-1");
        // A dot in a pod id cannot split the token.
        assert_eq!(state_reply_subject("a.b"), "clasp-state.reply.a%2Eb");
        assert!(is_state_reply_subject(&state_reply_subject("a.b")));
        assert!(is_state_request_subject(STATE_REQUEST_SUBJECT));
        for not in [
            "clasp-state.reply.",
            "clasp-state.reply.a.b",
            "clasp.reply.a",
            "clasp-state.req",
        ] {
            assert!(!is_state_reply_subject(not), "{not}");
        }
    }

    #[test]
    fn beats_round_trip_and_sit_with_the_state_subjects() {
        for beat in [PodBeat::Alive, PodBeat::Leaving] {
            assert_eq!(PodBeat::decode(&beat.encode()), Ok(beat));
        }
        assert_eq!(
            PodBeat::decode(&[STATE_SYNC_VERSION, 7]),
            Ok(PodBeat::Alive)
        );
        assert_eq!(
            PodBeat::decode(&[STATE_SYNC_VERSION]),
            Err(StateSyncError::Truncated)
        );
        assert_eq!(PodBeat::decode(&[]), Err(StateSyncError::Truncated));
        assert_eq!(
            PodBeat::decode(&[9, 0]),
            Err(StateSyncError::UnsupportedVersion(9))
        );
        assert!(is_pod_beat_subject(POD_BEAT_SUBJECT));
        for subject in [
            POD_BEAT_SUBJECT,
            STATE_REQUEST_SUBJECT,
            &state_reply_subject("pod-1"),
        ] {
            assert!(is_state_sync_subject(subject), "{subject}");
        }
        for not in ["clasp.alive", "clasp-stateful.x", "clasp-state"] {
            assert!(!is_state_sync_subject(not), "{not}");
        }
    }

    #[test]
    fn request_round_trips() {
        let req = StateRequest {
            pattern: "/room/**".to_string(),
        };
        assert_eq!(StateRequest::decode(&req.encode()).unwrap(), req);
        assert_eq!(StateRequest::decode(&[]), Err(StateSyncError::Truncated));
        assert_eq!(
            StateRequest::decode(&[9, b'/']),
            Err(StateSyncError::UnsupportedVersion(9))
        );
        assert_eq!(
            StateRequest::decode(&[1, 0xff]),
            Err(StateSyncError::InvalidUtf8)
        );
    }

    #[test]
    fn reply_round_trips() {
        let reply = StateReply {
            entries: vec![
                StateEntry {
                    origin: "pod-a".to_string(),
                    frame: Bytes::from_static(b"\x53\x00\x00\x01\x21"),
                },
                StateEntry {
                    origin: String::new(),
                    frame: Bytes::new(),
                },
            ],
        };
        let encoded = reply.encode();
        assert_eq!(
            encoded.len(),
            1 + reply
                .entries
                .iter()
                .map(StateReply::entry_len)
                .sum::<usize>()
        );
        assert_eq!(StateReply::decode(&encoded).unwrap(), reply);
        assert_eq!(StateReply::decode(&[1]).unwrap(), StateReply::default());
    }

    #[test]
    fn a_damaged_reply_is_an_error_not_a_panic() {
        let reply = StateReply {
            entries: vec![StateEntry {
                origin: "pod-a".to_string(),
                frame: Bytes::from_static(b"frame"),
            }],
        };
        let encoded = reply.encode();
        for cut in 2..encoded.len() {
            assert_eq!(
                StateReply::decode(&encoded[..cut]),
                Err(StateSyncError::Truncated),
                "cut at {cut}"
            );
        }
        let mut bad = encoded.to_vec();
        bad[3] = 0xff; // inside the origin
        assert_eq!(StateReply::decode(&bad), Err(StateSyncError::InvalidUtf8));
        assert_eq!(
            StateReply::decode(&[2]),
            Err(StateSyncError::UnsupportedVersion(2))
        );
        // A frame length far beyond the input.
        assert_eq!(
            StateReply::decode(&[1, 0, 0, 0xff, 0xff, 0xff, 0xff]),
            Err(StateSyncError::Truncated)
        );
    }
}

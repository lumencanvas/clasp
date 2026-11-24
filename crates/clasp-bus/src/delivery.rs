//! Direct delivery between pods: the per-pod mailbox subject and its envelope.
//!
//! Signals fan out by address, but some frames are addressed to one session
//! (a reply, a targeted delivery). When that session is connected to another
//! pod, the sending pod looks the owner up in the presence store and publishes
//! the frame to the owner's mailbox subject. The owner subscribes to its own
//! mailbox and writes the frame to the session.
//!
//! Mailbox subjects live under [`DELIVERY_SUBJECT_ROOT`], a different first
//! NATS token from the address root `clasp`. A `/**` subscriber's `clasp.>`
//! interest therefore never captures mailbox traffic, and no client address
//! can map into the mailbox namespace: every address subject starts with the
//! token `clasp`, and `clasp-direct` is a different token, not a child of it.
//!
//! The envelope is a small hand-rolled binary format. Decoding is bounds
//! checked and never panics, whatever the input.

use bytes::{BufMut, Bytes, BytesMut};

use crate::subject::encode_segment;

/// First NATS token of every direct-delivery mailbox subject.
///
/// Deliberately not [`DEFAULT_SUBJECT_ROOT`](crate::DEFAULT_SUBJECT_ROOT) and
/// not a subject below it. A bus configured with a custom address root must
/// not pick this value.
pub const DELIVERY_SUBJECT_ROOT: &str = "clasp-direct";

/// The envelope wire version this build writes and accepts.
pub const DELIVERY_VERSION: u8 = 1;

/// Longest `target_session`, in UTF-8 bytes, that an envelope can carry (the
/// length field is a `u16`).
pub const MAX_DELIVERY_TARGET_LEN: usize = u16::MAX as usize;

/// Bytes before the target: version, then the big-endian target length.
const HEADER_LEN: usize = 3;

/// The mailbox subject for `pod_id`: `clasp-direct.<encoded pod id>`.
///
/// The pod id goes through the same segment encoder as address segments, so a
/// pod id containing dots, wildcards, or spaces is one literal token: it can
/// neither split into more tokens nor widen into a wildcard. An empty pod id
/// encodes to the token `%`.
pub fn delivery_subject(pod_id: &str) -> String {
    let token = encode_segment(pod_id);
    let mut subject = String::with_capacity(DELIVERY_SUBJECT_ROOT.len() + 1 + token.len());
    subject.push_str(DELIVERY_SUBJECT_ROOT);
    subject.push('.');
    subject.push_str(&token);
    subject
}

/// Whether `subject` is a mailbox subject: the delivery root followed by
/// exactly one non-empty token.
pub fn is_delivery_subject(subject: &str) -> bool {
    match subject.split_once('.') {
        Some((root, token)) => {
            root == DELIVERY_SUBJECT_ROOT && !token.is_empty() && !token.contains('.')
        }
        None => false,
    }
}

/// Why an envelope could not be decoded.
#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryError {
    /// The version byte is not one this build understands.
    #[error("unsupported delivery envelope version {0}")]
    UnsupportedVersion(u8),
    /// The input ends before the header or the target is complete.
    #[error("delivery envelope is truncated")]
    Truncated,
    /// The target session id is not valid UTF-8.
    #[error("delivery envelope target is not valid UTF-8")]
    InvalidUtf8,
}

/// A frame on its way to one session on another pod.
///
/// Wire format: `[version u8 = 1][target_len u16 BE][target utf8][frame]`,
/// where the frame is everything after the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryEnvelope {
    /// The session the frame is for.
    pub target_session: String,
    /// An already-encoded CLASP frame for the target session. The receiving
    /// pod writes it to the session as is.
    pub frame: Bytes,
}

impl DeliveryEnvelope {
    /// Encode to the wire format.
    ///
    /// A `target_session` longer than [`MAX_DELIVERY_TARGET_LEN`] bytes cannot
    /// be represented. Rather than panic or write a length that does not match
    /// the target, this returns an empty buffer, which every decoder rejects
    /// as truncated. Router session ids are far below the limit.
    pub fn encode(&self) -> Bytes {
        let target = self.target_session.as_bytes();
        let Ok(target_len) = u16::try_from(target.len()) else {
            return Bytes::new();
        };
        let mut buf = BytesMut::with_capacity(HEADER_LEN + target.len() + self.frame.len());
        buf.put_u8(DELIVERY_VERSION);
        buf.put_u16(target_len);
        buf.put_slice(target);
        buf.put_slice(&self.frame);
        buf.freeze()
    }

    /// Decode from the wire format. Never panics: an unknown version, a
    /// truncated input, and a target that is not UTF-8 are all errors.
    pub fn decode(bytes: &[u8]) -> Result<Self, DeliveryError> {
        let (&version, rest) = bytes.split_first().ok_or(DeliveryError::Truncated)?;
        if version != DELIVERY_VERSION {
            return Err(DeliveryError::UnsupportedVersion(version));
        }
        let (Some(&hi), Some(&lo)) = (rest.first(), rest.get(1)) else {
            return Err(DeliveryError::Truncated);
        };
        let rest = &rest[2..];
        let target_len = usize::from(u16::from_be_bytes([hi, lo]));
        if rest.len() < target_len {
            return Err(DeliveryError::Truncated);
        }
        let (target, frame) = rest.split_at(target_len);
        let target_session = std::str::from_utf8(target)
            .map_err(|_| DeliveryError::InvalidUtf8)?
            .to_string();
        Ok(Self {
            target_session,
            frame: Bytes::copy_from_slice(frame),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subject::{decode_segment, DEFAULT_SUBJECT_ROOT};

    /// Minimal NATS subject matcher: `*` matches exactly one token, `>`
    /// matches one or more trailing tokens.
    fn nats_matches(subscription: &str, subject: &str) -> bool {
        let sub: Vec<&str> = subscription.split('.').collect();
        let subj: Vec<&str> = subject.split('.').collect();
        let mut i = 0;
        while i < sub.len() {
            if sub[i] == ">" {
                return subj.len() > i;
            }
            if i >= subj.len() {
                return false;
            }
            if sub[i] != "*" && sub[i] != subj[i] {
                return false;
            }
            i += 1;
        }
        i == subj.len()
    }

    /// Deterministic xorshift generator, so the fuzz tests need no dependency
    /// and a failure reproduces.
    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn bytes(&mut self, len: usize) -> Vec<u8> {
            (0..len).map(|_| (self.next() >> 24) as u8).collect()
        }
    }

    const ODD_POD_IDS: &[&str] = &[
        "pod-1",
        "",
        "pod.with.dots",
        "*",
        ">",
        "pod.>",
        "a.*.b",
        "pod with space",
        " ",
        ".",
        "..",
        "clasp",
        "clasp.>",
        "%",
        "%2E",
        "pod/slash:colon",
        "\u{00fc}\u{00f1}\u{00ef}-\u{65e5}\u{672c}",
        "tab\there\nnewline",
    ];

    fn envelope(target: &str, frame: &[u8]) -> DeliveryEnvelope {
        DeliveryEnvelope {
            target_session: target.to_string(),
            frame: Bytes::copy_from_slice(frame),
        }
    }

    #[test]
    fn roundtrip() {
        let cases = [
            envelope("session-1", b"\x53\x01frame bytes"),
            envelope("", b"frame for an empty target"),
            envelope("session-1", b""),
            envelope("", b""),
            envelope("sess:colon/slash space \u{00e9}\u{4e2d}", &[0, 255, 1, 254]),
            envelope(&"s".repeat(MAX_DELIVERY_TARGET_LEN), b"max length target"),
        ];
        for env in cases {
            let wire = env.encode();
            assert_eq!(DeliveryEnvelope::decode(&wire), Ok(env));
        }
    }

    #[test]
    fn wire_layout_is_version_length_target_frame() {
        let wire = envelope("ab", b"\x01\x02\x03").encode();
        assert_eq!(&wire[..], &[1, 0, 2, b'a', b'b', 1, 2, 3]);
        // The length is big-endian.
        let long = envelope(&"x".repeat(0x0102), b"").encode();
        assert_eq!(&long[..3], &[1, 0x01, 0x02]);
    }

    #[test]
    fn frame_bytes_resembling_a_header_pass_through() {
        let inner = envelope("inner", b"payload").encode();
        let outer = envelope("outer", &inner);
        let decoded = DeliveryEnvelope::decode(&outer.encode()).unwrap();
        assert_eq!(decoded.target_session, "outer");
        assert_eq!(decoded.frame, inner);
    }

    #[test]
    fn oversized_target_encodes_to_an_undecodable_buffer() {
        let env = envelope(&"s".repeat(MAX_DELIVERY_TARGET_LEN + 1), b"frame");
        let wire = env.encode();
        assert!(wire.is_empty());
        assert_eq!(
            DeliveryEnvelope::decode(&wire),
            Err(DeliveryError::Truncated)
        );
    }

    #[test]
    fn unknown_version_is_an_error() {
        let mut wire = envelope("session-1", b"frame").encode().to_vec();
        for version in [0u8, 2, 3, 0x7f, 0xff] {
            wire[0] = version;
            assert_eq!(
                DeliveryEnvelope::decode(&wire),
                Err(DeliveryError::UnsupportedVersion(version))
            );
        }
    }

    #[test]
    fn invalid_utf8_target_is_an_error() {
        let wire = [1u8, 0, 2, 0xff, 0xfe, b'f'];
        assert_eq!(
            DeliveryEnvelope::decode(&wire),
            Err(DeliveryError::InvalidUtf8)
        );
        // A multi-byte character cut in half by the length field.
        let wire = [1u8, 0, 1, 0xc3, 0xa9];
        assert_eq!(
            DeliveryEnvelope::decode(&wire),
            Err(DeliveryError::InvalidUtf8)
        );
    }

    #[test]
    fn every_truncation_errors_or_decodes_without_panic() {
        let env = envelope("session-\u{00e9}-1", b"some frame bytes");
        let wire = env.encode();
        let header_and_target = HEADER_LEN + env.target_session.len();
        for len in 0..=wire.len() {
            let result = DeliveryEnvelope::decode(&wire[..len]);
            if len < header_and_target {
                assert_eq!(
                    result,
                    Err(DeliveryError::Truncated),
                    "a cut at {len} is inside the header or target"
                );
            } else {
                // The frame is "the rest", so a cut inside it is a valid
                // envelope with a shorter frame. The target is intact.
                let decoded = result.expect("a cut inside the frame still decodes");
                assert_eq!(decoded.target_session, env.target_session);
                assert_eq!(&decoded.frame[..], &wire[header_and_target..len]);
            }
        }
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..20_000 {
            let len = (rng.next() % 64) as usize;
            let mut input = rng.bytes(len);
            // Half the inputs get a valid version byte so the fuzz reaches
            // the length and UTF-8 paths rather than stopping at byte zero.
            if rng.next() & 1 == 0 {
                if let Some(first) = input.first_mut() {
                    *first = DELIVERY_VERSION;
                }
            }
            if let Ok(decoded) = DeliveryEnvelope::decode(&input) {
                // Whatever decodes must encode back to the same bytes.
                assert_eq!(&decoded.encode()[..], &input[..]);
            }
        }
    }

    #[test]
    fn mutated_valid_envelopes_never_panic() {
        let mut rng = XorShift(0x0123_4567_89AB_CDEF);
        let wire = envelope("session-1", b"a frame of moderate length").encode();
        for _ in 0..20_000 {
            let mut input = wire.to_vec();
            let flips = 1 + (rng.next() % 3) as usize;
            for _ in 0..flips {
                let at = (rng.next() as usize) % input.len();
                input[at] = (rng.next() >> 16) as u8;
            }
            input.truncate((rng.next() as usize) % (input.len() + 1));
            let _ = DeliveryEnvelope::decode(&input);
        }
    }

    #[test]
    fn subject_is_root_plus_one_encoded_token() {
        assert_eq!(delivery_subject("pod-1"), "clasp-direct.pod-1");
        assert_eq!(delivery_subject(""), "clasp-direct.%");
        assert_eq!(delivery_subject("pod.a"), "clasp-direct.pod%2Ea");
        assert_eq!(delivery_subject("*"), "clasp-direct.%2A");
        assert_eq!(delivery_subject(">"), "clasp-direct.%3E");
        assert_eq!(delivery_subject("pod a"), "clasp-direct.pod%20a");

        for pod_id in ODD_POD_IDS {
            let subject = delivery_subject(pod_id);
            let tokens: Vec<&str> = subject.split('.').collect();
            assert_eq!(tokens.len(), 2, "{pod_id:?} must stay one token");
            assert_eq!(tokens[0], DELIVERY_SUBJECT_ROOT);
            assert!(
                !tokens[1].is_empty() && !tokens[1].contains(['*', '>', ' ', '\t', '\r', '\n']),
                "{pod_id:?} produced an unsafe token {:?}",
                tokens[1]
            );
            assert_eq!(decode_segment(tokens[1]).as_deref(), Some(*pod_id));
            assert!(is_delivery_subject(&subject));
        }
    }

    #[test]
    fn distinct_pod_ids_get_distinct_subjects() {
        for (i, a) in ODD_POD_IDS.iter().enumerate() {
            for b in &ODD_POD_IDS[i + 1..] {
                assert_ne!(delivery_subject(a), delivery_subject(b), "{a:?} vs {b:?}");
                // No mailbox is a wildcard that captures another mailbox.
                assert!(!nats_matches(&delivery_subject(a), &delivery_subject(b)));
                assert!(!nats_matches(&delivery_subject(b), &delivery_subject(a)));
            }
        }
    }

    #[test]
    fn is_delivery_subject_accepts_only_mailboxes() {
        assert!(is_delivery_subject("clasp-direct.pod-1"));
        assert!(is_delivery_subject("clasp-direct.%"));
        for not_a_mailbox in [
            "",
            "clasp-direct",
            "clasp-direct.",
            "clasp-direct.a.b",
            "clasp-direct..a",
            "clasp.pod-1",
            "clasp",
            "clasp.clasp-direct.pod-1",
            "clasp-directx.pod-1",
            "xclasp-direct.pod-1",
            ".clasp-direct.pod-1",
        ] {
            assert!(!is_delivery_subject(not_a_mailbox), "{not_a_mailbox:?}");
        }
    }

    #[test]
    fn address_interest_never_captures_a_mailbox() {
        assert_ne!(DELIVERY_SUBJECT_ROOT, DEFAULT_SUBJECT_ROOT);
        // The two subjects a `/**` subscriber holds, plus the widest interests
        // any address pattern can map to under the address root.
        let address_interests = ["clasp.>", "clasp", "clasp.*", "clasp.*.>"];
        for pod_id in ODD_POD_IDS {
            let subject = delivery_subject(pod_id);
            assert_ne!(
                subject.split('.').next(),
                Some(DEFAULT_SUBJECT_ROOT),
                "the first token must not be the address root"
            );
            for interest in address_interests {
                assert!(
                    !nats_matches(interest, &subject),
                    "{interest:?} must not match {subject:?}"
                );
            }
        }
    }

    #[test]
    fn no_address_subject_is_a_mailbox() {
        use crate::subject::publish_subject;
        use clasp_core::address::Address;
        for addr in [
            "/clasp-direct/pod-1",
            "/pod-1",
            "/clasp-direct",
            "/a/b/c",
            "/direct/pod-1",
        ] {
            let subject = publish_subject(DEFAULT_SUBJECT_ROOT, &Address::parse(addr).unwrap());
            assert!(!is_delivery_subject(&subject), "{addr} mapped to {subject}");
        }
    }
}

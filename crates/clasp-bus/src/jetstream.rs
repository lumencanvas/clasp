//! A cluster-wide event log on NATS JetStream (feature `nats`).
//!
//! Router pods that share a [`JetStreamLog`] see the logged events in one
//! order with one numbering: the stream sequence. A pod appends an event
//! with [`JetStreamLog::append`] instead of fanning it out itself, reads
//! the appended events its subscribers can match, its own included, from
//! [`JetStreamLog::live_on`], and delivers them to its local subscribers
//! with that sequence. A subscriber
//! that comes back with the last sequence it saw is caught up from
//! [`JetStreamLog::read`].
//!
//! The stream is limited by age and size and keeps payloads at rest on the
//! NATS server for that long.

use std::time::Duration;

use async_nats::jetstream::{
    self,
    consumer::{pull, AckPolicy, DeliverPolicy},
    message::PublishMessage,
    stream::{self, StorageType},
};
use bytes::Bytes;
use futures::{Stream, StreamExt};

use crate::bus::{BusError, BusResult};

/// The default stream name.
pub const DEFAULT_LOG_STREAM: &str = "CLASP_EVENTS";

/// The default subject root of logged events. Kept apart from the signal
/// bus root (`clasp`) so the bus's wide interests never pick them up.
pub const DEFAULT_LOG_SUBJECT_ROOT: &str = "clasp-log";

/// The header that names the session that published an event.
pub const AUTHOR_HEADER: &str = "Clasp-Author";

/// Longest a catch-up read may take before it is abandoned.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How the stream is set up.
#[derive(Debug, Clone)]
pub struct JetStreamLogConfig {
    /// Stream name.
    pub stream: String,
    /// Subject root; events go to `<root>.<encoded address>`.
    pub subject_root: String,
    /// Oldest event kept.
    pub max_age: Duration,
    /// Most bytes kept.
    pub max_bytes: i64,
    /// Stream replicas (1 on a single NATS server).
    pub replicas: usize,
    /// Keep the stream in memory instead of on disk.
    pub memory: bool,
}

impl Default for JetStreamLogConfig {
    fn default() -> Self {
        Self {
            stream: DEFAULT_LOG_STREAM.to_string(),
            subject_root: DEFAULT_LOG_SUBJECT_ROOT.to_string(),
            max_age: Duration::from_secs(600),
            max_bytes: 256 * 1024 * 1024,
            replicas: 1,
            memory: false,
        }
    }
}

/// One event read from the log.
#[derive(Debug, Clone)]
pub struct LogEntry {
    /// The stream sequence: the event's position, the same on every pod.
    pub seq: u64,
    /// The encoded PUBLISH that was appended.
    pub payload: Bytes,
    /// The session that published it, if the header was present.
    pub author: Option<String>,
}

impl LogEntry {
    fn from_message(message: &jetstream::Message) -> BusResult<Self> {
        let info = message
            .info()
            .map_err(|e| BusError::Subscribe(format!("event log message without info: {e}")))?;
        Ok(Self {
            seq: info.stream_sequence,
            payload: message.payload.clone(),
            author: message
                .headers
                .as_ref()
                .and_then(|h| h.get(AUTHOR_HEADER))
                .map(|v| v.as_str().to_string()),
        })
    }
}

/// The oldest and newest sequence the stream holds. When it is empty,
/// `first` is one past `last`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogBounds {
    /// Oldest sequence held.
    pub first: u64,
    /// Newest sequence assigned.
    pub last: u64,
}

/// A JetStream stream used as a cluster-wide event log.
pub struct JetStreamLog {
    context: jetstream::Context,
    stream: String,
    subject_root: String,
}

impl JetStreamLog {
    /// Create the stream, or update the existing one to `config`.
    pub async fn open(client: async_nats::Client, config: JetStreamLogConfig) -> BusResult<Self> {
        let context = jetstream::new(client);
        let stream_config = stream::Config {
            name: config.stream.clone(),
            subjects: vec![format!("{}.>", config.subject_root)],
            max_age: config.max_age,
            max_bytes: config.max_bytes,
            num_replicas: config.replicas.max(1),
            storage: if config.memory {
                StorageType::Memory
            } else {
                StorageType::File
            },
            ..Default::default()
        };
        let connection = |e: String| BusError::Connection(format!("event log stream: {e}"));
        match context.get_stream(&config.stream).await {
            Ok(_) => {
                context
                    .update_stream(stream_config)
                    .await
                    .map_err(|e| connection(e.to_string()))?;
            }
            Err(_) => {
                context
                    .get_or_create_stream(stream_config)
                    .await
                    .map_err(|e| connection(e.to_string()))?;
            }
        }
        Ok(Self {
            context,
            stream: config.stream,
            subject_root: config.subject_root,
        })
    }

    /// The subject root events are appended under.
    pub fn subject_root(&self) -> &str {
        &self.subject_root
    }

    /// Append an encoded PUBLISH to `subject` and return its sequence once
    /// the stream has stored it. `msg_id` lets the stream drop a retried
    /// append within its duplicate window.
    pub async fn append(
        &self,
        subject: &str,
        payload: Bytes,
        msg_id: &str,
        author: &str,
    ) -> BusResult<u64> {
        let publish = PublishMessage::build()
            .payload(payload)
            .message_id(msg_id)
            .header(AUTHOR_HEADER, author);
        let ack = self
            .context
            .send_publish(subject.to_string(), publish)
            .await
            .map_err(|e| BusError::Publish(format!("event log append: {e}")))?
            .await
            .map_err(|e| BusError::Publish(format!("event log append: {e}")))?;
        Ok(ack.sequence)
    }

    /// The sequences the stream holds now.
    pub async fn bounds(&self) -> BusResult<LogBounds> {
        let stream = self.get_stream().await?;
        let info = stream
            .get_info()
            .await
            .map_err(|e| BusError::Subscribe(format!("event log info: {e}")))?;
        Ok(LogBounds {
            first: info.state.first_sequence,
            last: info.state.last_sequence,
        })
    }

    /// Every event after `after`, in order, then each new one as it is
    /// appended. The consumer is ordered: if it falls out of step with the
    /// server it is recreated where it left off.
    pub async fn live(
        &self,
        after: u64,
    ) -> BusResult<impl Stream<Item = BusResult<LogEntry>> + Send + Unpin> {
        self.ordered(after, &[format!("{}.>", self.subject_root)], None)
            .await
    }

    /// As [`live`](Self::live), for the events on any of `subjects` only,
    /// read by a consumer called `name` that [`end_live`](Self::end_live)
    /// deletes. NATS refuses subjects that overlap, such as `root.a.>` with
    /// `root.a.b`; `root.a` with `root.a.>` do not.
    pub async fn live_on(
        &self,
        after: u64,
        subjects: &[String],
        name: &str,
    ) -> BusResult<impl Stream<Item = BusResult<LogEntry>> + Send + Unpin> {
        self.ordered(after, subjects, Some(name.to_string())).await
    }

    /// Delete the consumer `name` made by [`live_on`](Self::live_on), once
    /// its stream is dropped, rather than leaving it to expire after 30 s
    /// without reads. One the client recreated after losing step with the
    /// server has another name and still expires that way.
    pub async fn end_live(&self, name: &str) -> BusResult<()> {
        let stream = self.get_stream().await?;
        stream
            .delete_consumer(name)
            .await
            .map(|_| ())
            .map_err(|e| BusError::Subscribe(format!("event log consumer {name}: {e}")))
    }

    async fn ordered(
        &self,
        after: u64,
        subjects: &[String],
        name: Option<String>,
    ) -> BusResult<impl Stream<Item = BusResult<LogEntry>> + Send + Unpin> {
        let stream = self.get_stream().await?;
        let consumer = stream
            .create_consumer(pull::OrderedConfig {
                name,
                filter_subjects: subjects.to_vec(),
                deliver_policy: DeliverPolicy::ByStartSequence {
                    start_sequence: after + 1,
                },
                ..Default::default()
            })
            .await
            .map_err(|e| BusError::Subscribe(format!("event log consumer: {e}")))?;
        let messages = consumer
            .messages()
            .await
            .map_err(|e| BusError::Subscribe(format!("event log consumer: {e}")))?;
        Ok(messages.map(|message| match message {
            Ok(message) => LogEntry::from_message(&message),
            Err(e) => Err(BusError::Subscribe(format!("event log consumer: {e}"))),
        }))
    }

    /// The events after `after` up to and including `through` on any of
    /// `subjects`, in order.
    pub async fn read(
        &self,
        after: u64,
        through: u64,
        subjects: &[String],
    ) -> BusResult<Vec<LogEntry>> {
        if through <= after {
            return Ok(Vec::new());
        }
        let stream = self.get_stream().await?;
        let consumer = stream
            .create_consumer(pull::Config {
                deliver_policy: DeliverPolicy::ByStartSequence {
                    start_sequence: after + 1,
                },
                ack_policy: AckPolicy::None,
                filter_subjects: subjects.to_vec(),
                inactive_threshold: Duration::from_secs(30),
                memory_storage: true,
                ..Default::default()
            })
            .await
            .map_err(|e| BusError::Subscribe(format!("event log read: {e}")))?;
        let name = consumer.cached_info().name.clone();
        let pending = consumer.cached_info().num_pending;

        let read = async {
            let mut entries = Vec::new();
            if pending == 0 {
                return Ok(entries);
            }
            let mut messages = consumer
                .messages()
                .await
                .map_err(|e| BusError::Subscribe(format!("event log read: {e}")))?;
            while let Some(message) = messages.next().await {
                let message =
                    message.map_err(|e| BusError::Subscribe(format!("event log read: {e}")))?;
                let entry = LogEntry::from_message(&message)?;
                let remaining = message.info().map(|i| i.pending).unwrap_or(0);
                if entry.seq > through {
                    break;
                }
                let last = entry.seq == through || remaining == 0;
                entries.push(entry);
                if last {
                    break;
                }
            }
            Ok(entries)
        };
        let result = tokio::time::timeout(READ_TIMEOUT, read)
            .await
            .unwrap_or_else(|_| Err(BusError::Subscribe("event log read timed out".to_string())));
        let _ = stream.delete_consumer(&name).await;
        result
    }

    async fn get_stream(&self) -> BusResult<stream::Stream> {
        self.context
            .get_stream(&self.stream)
            .await
            .map_err(|e| BusError::Subscribe(format!("event log stream {}: {e}", self.stream)))
    }
}

#[cfg(test)]
mod tests {
    //! These need a NATS server with JetStream. To run:
    //!
    //! ```bash
    //! docker run --rm -d -p 4222:4222 nats:2.11-alpine -js
    //! cargo test -p clasp-bus --features nats jetstream -- --ignored
    //! ```
    //!
    //! `TEST_NATS_URL` overrides the default `nats://localhost:4222`.

    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn nats_url() -> String {
        std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_string())
    }

    /// A log on a stream and subject root of its own, so tests do not see
    /// each other's events. Returns the stream name for `delete`.
    async fn test_log() -> (JetStreamLog, String) {
        static N: AtomicU32 = AtomicU32::new(0);
        let tag = format!(
            "{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let client = async_nats::connect(nats_url()).await.expect("NATS");
        let config = JetStreamLogConfig {
            stream: format!("CLASP_TEST_{tag}"),
            subject_root: format!("clasp-log-test-{tag}"),
            memory: true,
            ..Default::default()
        };
        let stream = config.stream.clone();
        (JetStreamLog::open(client, config).await.unwrap(), stream)
    }

    async fn delete(stream: &str) {
        let client = async_nats::connect(nats_url()).await.unwrap();
        let _ = jetstream::new(client).delete_stream(stream).await;
    }

    fn subject(log: &JetStreamLog, tail: &str) -> String {
        format!("{}.{tail}", log.subject_root())
    }

    #[tokio::test]
    #[ignore = "requires a NATS server with JetStream"]
    async fn appends_are_numbered_and_read_live_in_order() {
        let (log, stream) = test_log().await;
        let a = log
            .append(
                &subject(&log, "chat.a"),
                Bytes::from_static(b"1"),
                "p:1",
                "s1",
            )
            .await
            .unwrap();
        let mut live = log.live(a - 1).await.unwrap();
        let b = log
            .append(
                &subject(&log, "chat.b"),
                Bytes::from_static(b"2"),
                "p:2",
                "s2",
            )
            .await
            .unwrap();
        assert_eq!(b, a + 1);

        let first = live.next().await.unwrap().unwrap();
        let second = live.next().await.unwrap().unwrap();
        assert_eq!((first.seq, &first.payload[..]), (a, &b"1"[..]));
        assert_eq!(first.author.as_deref(), Some("s1"));
        assert_eq!((second.seq, second.author.as_deref()), (b, Some("s2")));
        assert_eq!(log.bounds().await.unwrap(), LogBounds { first: a, last: b });
        delete(&stream).await;
    }

    #[tokio::test]
    #[ignore = "requires a NATS server with JetStream"]
    async fn a_retried_append_is_stored_once() {
        let (log, stream) = test_log().await;
        let s = subject(&log, "chat.a");
        let a = log
            .append(&s, Bytes::from_static(b"x"), "p:7", "s")
            .await
            .unwrap();
        let again = log
            .append(&s, Bytes::from_static(b"x"), "p:7", "s")
            .await
            .unwrap();
        assert_eq!(a, again);
        assert_eq!(log.bounds().await.unwrap().last, a);
        delete(&stream).await;
    }

    #[tokio::test]
    #[ignore = "requires a NATS server with JetStream"]
    async fn read_returns_the_range_on_the_subjects_asked_for() {
        let (log, stream) = test_log().await;
        let mut seqs = Vec::new();
        for (i, tail) in ["chat.a", "lights.1", "chat.b", "chat.c", "chat.d"]
            .iter()
            .enumerate()
        {
            let seq = log
                .append(
                    &subject(&log, tail),
                    Bytes::from(tail.to_string()),
                    &format!("p:{i}"),
                    "s",
                )
                .await
                .unwrap();
            seqs.push(seq);
        }
        let chat = vec![subject(&log, "chat.>")];

        let read = log.read(seqs[0], seqs[3], &chat).await.unwrap();
        let got: Vec<u64> = read.iter().map(|e| e.seq).collect();
        assert_eq!(got, vec![seqs[2], seqs[3]], "after, through, chat only");

        let all = log.read(0, seqs[4], &chat).await.unwrap();
        assert_eq!(all.len(), 4);

        let none = log
            .read(seqs[0], seqs[4], &[subject(&log, "nothing.>")])
            .await
            .unwrap();
        assert!(none.is_empty(), "no match returns at once");
        assert!(log.read(seqs[4], seqs[4], &chat).await.unwrap().is_empty());
        delete(&stream).await;
    }

    /// A namespace is read as its own address and everything under it,
    /// two subjects NATS takes together, and nothing else is.
    #[tokio::test]
    #[ignore = "requires a NATS server with JetStream"]
    async fn live_on_reads_only_the_subjects_asked_for() {
        let (log, stream) = test_log().await;
        let filter = [subject(&log, "chat"), subject(&log, "chat.>")];
        let mut live = log.live_on(0, &filter, "live-on-test").await.unwrap();
        let mut wanted = Vec::new();
        for tail in ["lights.1", "chat", "chat.a", "chats.b", "chat.a.b"] {
            let seq = log
                .append(
                    &subject(&log, tail),
                    Bytes::new(),
                    &format!("p:{tail}"),
                    "s",
                )
                .await
                .unwrap();
            if tail == "chat" || tail.starts_with("chat.") {
                wanted.push(seq);
            }
        }
        let mut got = Vec::new();
        for _ in 0..wanted.len() {
            got.push(live.next().await.unwrap().unwrap().seq);
        }
        assert_eq!(got, wanted);
        let more = tokio::time::timeout(Duration::from_millis(200), live.next()).await;
        assert!(more.is_err(), "nothing else arrives");

        drop(live);
        log.end_live("live-on-test").await.unwrap();
        let mut left = jetstream::new(async_nats::connect(nats_url()).await.unwrap())
            .get_stream(&stream)
            .await
            .unwrap();
        assert_eq!(left.info().await.unwrap().state.consumer_count, 0);
        delete(&stream).await;
    }
}

//! Harness for egress tests: scripted connections whose transport runs the
//! egress oracle on every frame the router writes, and a small policy with
//! one rule of each kind the relay's app config has.

use super::*;
use crate::delivery::{oracle, SnapshotFilter, Visibility};
use bytes::Bytes;
use clasp_core::{HelloMessage, ParamValue, Value};
use std::sync::{OnceLock, Weak};
use tokio::sync::mpsc;

/// One rule of each kind:
///
/// - `/hidden/**`: nobody.
/// - `/own/{user}/**`: only the session whose subject is `user`.
/// - `/room/{r}/members/{uid}`: everyone.
/// - `/room/{r}/**` otherwise: sessions whose subject has a non-null
///   `/room/{r}/members/{subject}`.
/// - `/redact/**`: everyone, without the `secret` field of a map.
/// - anything else: everyone.
pub(super) struct TestPolicy;

impl TestPolicy {
    fn visible(address: &str, subject: &str, state: &RouterState) -> bool {
        let segments: Vec<&str> = address.trim_start_matches('/').split('/').collect();
        match segments.as_slice() {
            ["hidden", ..] => false,
            ["own", user, ..] => *user == subject,
            ["room", _, "members", _] => true,
            ["room", room, ..] => state
                .get(&format!("/room/{room}/members/{subject}"))
                .is_some_and(|v| !matches!(v, Value::Null)),
            _ => true,
        }
    }

    fn redact(address: &str, value: Value) -> Value {
        match value {
            Value::Map(mut map) if address.starts_with("/redact/") => {
                map.remove("secret");
                Value::Map(map)
            }
            other => other,
        }
    }
}

impl SnapshotFilter for TestPolicy {
    fn filter_snapshot(
        &self,
        params: Vec<ParamValue>,
        session: &Session,
        state: &RouterState,
    ) -> Vec<ParamValue> {
        let subject = session.subject.as_deref().unwrap_or("");
        params
            .into_iter()
            .filter(|p| Self::visible(&p.address, subject, state))
            .map(|mut p| {
                p.value = Self::redact(&p.address, p.value);
                p
            })
            .collect()
    }

    fn classify(&self, address: &str) -> Visibility {
        let segments: Vec<&str> = address.trim_start_matches('/').split('/').collect();
        match segments.as_slice() {
            ["hidden", ..] => Visibility::Hidden,
            ["redact", ..] => Visibility::Redacted,
            ["room", _, "members", _] => Visibility::Public,
            ["own", ..] | ["room", ..] => Visibility::PerRecipient,
            _ => Visibility::Public,
        }
    }
}

/// A token, its subject and scopes, for [`oracle_router`].
pub(super) struct Grant {
    pub token: &'static str,
    pub subject: &'static str,
    /// Comma-separated, as `parse_scopes` reads them.
    pub scopes: &'static str,
}

/// The grants the egress tests use. Alice reads everything (and may
/// federate it), Bob reads part of it, Carol may only write, Dave lives in
/// `/room`, Root is admin.
pub(super) const GRANTS: [Grant; 5] = [
    Grant {
        token: "cpsk_alicealicealicealicealicealice",
        subject: "alice",
        scopes: "read:/**,write:/**,federation:/**",
    },
    Grant {
        token: "cpsk_bobbobbobbobbobbobbobbobbobbob",
        subject: "bob",
        scopes: "read:/pub/**,read:/own/**,read:/room/**,read:/redact/**,read:/clasp/**,write:/**",
    },
    Grant {
        token: "cpsk_carolcarolcarolcarolcarolcaro",
        subject: "carol",
        scopes: "write:/**",
    },
    Grant {
        token: "cpsk_davedavedavedavedavedavedaved",
        subject: "dave",
        scopes: "read:/room/**,write:/room/**,write:/clasp/**",
    },
    Grant {
        token: "cpsk_rootrootrootrootrootrootrootr",
        subject: "root",
        scopes: "admin:/**",
    },
];

/// An authenticated router that knows [`GRANTS`] and applies [`TestPolicy`].
pub(super) fn oracle_router(config: RouterConfig) -> Router {
    router_with_grants(config, &GRANTS)
}

/// An authenticated router that knows `grants` and applies [`TestPolicy`].
pub(super) fn router_with_grants(config: RouterConfig, grants: &[Grant]) -> Router {
    let cpsk = clasp_core::CpskValidator::new();
    for grant in grants {
        let info = clasp_core::TokenInfo::new(
            grant.token.to_string(),
            clasp_core::security::parse_scopes(grant.scopes).unwrap(),
        )
        .with_subject(grant.subject);
        cpsk.register(grant.token.to_string(), info);
    }
    debug_assert!(grants.iter().all(|g| !g.scopes.contains(' ')));
    let mut router = Router::new(RouterConfig {
        security_mode: SecurityMode::Authenticated,
        ..config
    })
    .with_validator(cpsk);
    router.set_snapshot_filter(TestPolicy);
    router
}

/// Everything the oracle found, across every connection of a test.
pub(super) type Violations = Arc<parking_lot::Mutex<Vec<String>>>;

/// The server side of a scripted connection. Every frame is decoded and
/// checked against the session it is for.
struct OracleSender {
    session: Arc<OnceLock<Weak<Session>>>,
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    filter: Option<Arc<dyn SnapshotFilter>>,
    state: Arc<RouterState>,
    sent: Arc<parking_lot::Mutex<Vec<Message>>>,
    violations: Violations,
}

#[async_trait::async_trait]
impl TransportSender for OracleSender {
    async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.try_send(data)
    }

    fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
        let Ok((msg, _)) = codec::decode(&data) else {
            return Ok(());
        };
        if let Message::Welcome(welcome) = &msg {
            // The session is in the map before its WELCOME is sent.
            if let Some(session) = self.sessions.get(&welcome.session) {
                let _ = self.session.set(Arc::downgrade(session.value()));
            }
        }
        match self.session.get().and_then(Weak::upgrade) {
            Some(session) => {
                let found = oracle::check(&msg, &session, self.filter.as_deref(), &self.state);
                if !found.is_empty() {
                    self.violations.lock().extend(found);
                }
            }
            None => {
                if !matches!(msg, Message::Error(_) | Message::Welcome(_)) {
                    self.violations
                        .lock()
                        .push(format!("{:?} sent before the session exists", msg));
                }
            }
        }
        self.sent.lock().push(msg);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        true
    }

    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

struct ScriptedReceiver(mpsc::Receiver<TransportEvent>);

#[async_trait::async_trait]
impl TransportReceiver for ScriptedReceiver {
    async fn recv(&mut self) -> Option<TransportEvent> {
        self.0.recv().await
    }
}

/// A scripted client whose every inbound frame the oracle has checked.
pub(super) struct OraclePeer {
    inbound: mpsc::Sender<TransportEvent>,
    pub sent: Arc<parking_lot::Mutex<Vec<Message>>>,
    pub session_id: String,
}

impl OraclePeer {
    /// Connect to `router` with `token` and `features`, and wait for the
    /// WELCOME.
    pub(super) async fn connect(
        router: &Router,
        token: &str,
        features: Vec<String>,
        violations: &Violations,
    ) -> Self {
        let (inbound, rx) = mpsc::channel(1024);
        let sent = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sender = OracleSender {
            session: Arc::new(OnceLock::new()),
            sessions: Arc::clone(&router.sessions),
            filter: router.snapshot_filter.clone(),
            state: Arc::clone(&router.state),
            sent: Arc::clone(&sent),
            violations: Arc::clone(violations),
        };
        *router.running.write() = true;
        let addr = "127.0.0.1:1".parse().unwrap();
        let slot = router.connection_slot(addr).expect("under max_sessions");
        router.handle_connection(
            Arc::new(sender),
            ScriptedReceiver(rx),
            addr,
            "internal",
            slot,
        );
        let mut peer = Self {
            inbound,
            sent,
            session_id: String::new(),
        };
        peer.send(Message::Hello(HelloMessage {
            version: 2,
            name: "oracle-peer".to_string(),
            features,
            capabilities: None,
            token: Some(token.to_string()),
        }))
        .await;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            let id = peer.sent.lock().iter().find_map(|m| match m {
                Message::Welcome(w) => Some(w.session.clone()),
                _ => None,
            });
            if let Some(id) = id {
                peer.session_id = id;
                return peer;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no WELCOME for {token}");
    }

    pub(super) async fn send(&self, msg: Message) {
        self.inbound
            .send(TransportEvent::Data(codec::encode(&msg).unwrap()))
            .await
            .expect("connection task is gone");
    }
}

/// Fail with the first violations found, if any.
pub(super) fn assert_clean(violations: &Violations) {
    let found = violations.lock();
    if !found.is_empty() {
        let shown: Vec<&String> = found.iter().take(25).collect();
        panic!(
            "egress oracle: {} frame item(s) a session may not see were sent:\n{}",
            found.len(),
            shown
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// Small deterministic generator for the randomized tests.
pub(super) struct Rng(u64);

impl Rng {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub(super) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub(super) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub(super) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

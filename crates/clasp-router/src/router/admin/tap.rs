//! A live view of the signals crossing the router, for an operator.
//!
//! A tap is a session the router opens for itself. Its transport is a
//! channel instead of a socket, so frames reach it through the normal
//! delivery path, held to its scopes and the visibility policy like any
//! client's, and its subscriptions register cross-pod interest, so in a
//! cluster it sees what every pod delivers to its patterns. It never slows
//! delivery: when its channel is full, frames to it are dropped and
//! counted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use clasp_core::{Message, Scope, SignalType};
use clasp_transport::{TransportError, TransportSender};
use tokio::sync::{mpsc, Notify};

use super::{AdminError, RouterAdmin, TAP_FEATURE};
use crate::router::teardown::SharedHoldings;
use crate::session::{Peer, Session};
use crate::subscription::Subscription;

/// How often a tap marks its session active, so the idle sweep leaves it.
const TOUCH_EVERY: Duration = Duration::from_secs(20);

/// What a tap watches and as whom.
#[derive(Clone, Debug)]
pub struct TapOptions {
    /// Address patterns to watch, such as `/lumen/**`.
    pub patterns: Vec<String>,
    /// Signal types to watch: empty means all.
    pub types: Vec<SignalType>,
    /// Who is watching, for logs and the client list.
    pub actor: String,
    /// What the tap may see. An operator who may read everything passes
    /// `read:/**`.
    pub scopes: Vec<Scope>,
    /// Frames held for the reader before more are dropped.
    pub buffer: usize,
}

/// A running tap. Dropping it ends its session.
pub struct Tap {
    session: Arc<Session>,
    frames: mpsc::Receiver<Bytes>,
    closed: Arc<Closed>,
    holdings: SharedHoldings,
}

#[derive(Default)]
struct Closed {
    flag: AtomicBool,
    notify: Notify,
}

impl Closed {
    fn close(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    fn is_closed(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// The tap's end of the router: frames go into a channel, never waiting.
struct TapSender {
    frames: mpsc::Sender<Bytes>,
    closed: Arc<Closed>,
}

#[async_trait]
impl TransportSender for TapSender {
    async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.try_send(data)
    }

    fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
        if self.closed.is_closed() {
            return Err(TransportError::NotConnected);
        }
        self.frames.try_send(data).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => TransportError::BufferFull,
            mpsc::error::TrySendError::Closed(_) => TransportError::NotConnected,
        })
    }

    fn is_connected(&self) -> bool {
        !self.closed.is_closed() && !self.frames.is_closed()
    }

    async fn close(&self) -> clasp_transport::Result<()> {
        self.closed.close();
        Ok(())
    }
}

impl RouterAdmin {
    /// Open a tap on this router. It sees every SET, PUBLISH and bundle
    /// delivered to its patterns from now on, as a client holding
    /// `options.scopes` would.
    pub async fn tap(&self, options: TapOptions) -> Result<Tap, AdminError> {
        let (tx, rx) = mpsc::channel(options.buffer.max(16));
        let closed = Arc::new(Closed::default());
        let sender = TapSender {
            frames: tx,
            closed: Arc::clone(&closed),
        };
        let mut session = Session::new(
            Arc::new(sender),
            format!("console tap ({})", options.actor),
            vec![TAP_FEATURE.to_string()],
        );
        session.set_scopes_without_token(format!("console:{}", options.actor), options.scopes);
        session.set_peer(Peer {
            transport: "internal",
            addr: None,
        });
        let session = Arc::new(session);
        self.deliverer.attach(&session);
        self.sessions
            .insert(session.id.clone(), Arc::clone(&session));
        let tap = Tap {
            session,
            frames: rx,
            closed,
            holdings: self.holdings.clone(),
        };
        for (index, pattern) in options.patterns.iter().enumerate() {
            let id = index as u32 + 1;
            let subscription = Subscription::new(
                id,
                tap.session.id.clone(),
                pattern,
                options.types.clone(),
                Default::default(),
            )
            .map_err(|e| AdminError::InvalidAddress(e.to_string()))?;
            if !self.bus.add(&tap.session.id, id, pattern).await {
                return Err(AdminError::Limit(
                    "This server has reached its limit of distinct subscription patterns"
                        .to_string(),
                ));
            }
            self.subscriptions.add(subscription);
            tap.session.add_subscription(id);
        }
        Ok(tap)
    }
}

impl Tap {
    /// The next message delivered to the tap, or `None` once the router
    /// has closed it (it stopped, or the tap fell too far behind).
    pub async fn recv(&mut self) -> Option<Message> {
        loop {
            if self.closed.is_closed() {
                return None;
            }
            tokio::select! {
                frame = self.frames.recv() => {
                    let frame = frame?;
                    self.session.touch();
                    match clasp_core::codec::decode(&frame) {
                        Ok((message, _)) => return Some(message),
                        Err(_) => continue,
                    }
                }
                _ = self.closed.notify.notified() => return None,
                _ = tokio::time::sleep(TOUCH_EVERY) => self.session.touch(),
            }
        }
    }

    /// The tap's session id, as it appears in the session list.
    pub fn session_id(&self) -> &str {
        &self.session.id
    }

    /// Frames dropped for the tap because its reader fell behind.
    pub fn dropped(&self) -> u64 {
        self.session.total_drops()
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.closed.close();
        let holdings = self.holdings.clone();
        let id = self.session.id.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                holdings.get().teardown(&id).await;
            });
        }
    }
}

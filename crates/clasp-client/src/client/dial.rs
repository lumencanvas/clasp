//! How the client opens a connection: a WebSocket to its URL, or the
//! transport a [`Dialer`] gives it, such as one end of a channel into a
//! router in the same process. Reconnecting dials again the same way.

use super::*;
use futures::future::BoxFuture;
use std::future::Future;

/// An open connection, before the handshake.
pub(super) type Dialed = (Arc<dyn TransportSender>, Box<dyn TransportReceiver>);

/// Opens a connection each time the client connects or reconnects.
#[derive(Clone)]
pub struct Dialer(Arc<dyn Fn() -> BoxFuture<'static, Result<Dialed>> + Send + Sync>);

impl Dialer {
    /// A dialer from a function that opens a transport; an error it gives
    /// is the connection failing.
    pub fn new<F, Fut, S, R, E>(open: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::result::Result<(S, R), E>> + Send + 'static,
        S: TransportSender + 'static,
        R: TransportReceiver + 'static,
        E: std::fmt::Display,
    {
        Self(Arc::new(move || {
            let opening = open();
            Box::pin(async move {
                let (sender, receiver) = opening
                    .await
                    .map_err(|e| ClientError::ConnectionFailed(e.to_string()))?;
                Ok((
                    Arc::new(sender) as Arc<dyn TransportSender>,
                    Box::new(receiver) as Box<dyn TransportReceiver>,
                ))
            })
        }))
    }
}

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dialer")
    }
}

impl Clasp {
    pub(crate) fn set_dialer(&mut self, dialer: Dialer) {
        self.dialer = Some(dialer);
    }

    /// Open a connection: the dialer's, or a WebSocket to the URL.
    pub(super) async fn dial(&self) -> Result<Dialed> {
        if let Some(dialer) = &self.dialer {
            return (dialer.0)().await;
        }
        let (sender, receiver) = <WebSocketTransport as Transport>::connect(&self.url).await?;
        Ok((Arc::new(sender), Box::new(receiver)))
    }

    /// The HELLO that opens each connection.
    pub(super) fn hello(&self) -> Message {
        Message::Hello(HelloMessage {
            version: PROTOCOL_VERSION,
            name: self.name.clone(),
            features: self.hello_features(),
            capabilities: None,
            token: self.token.clone(),
        })
    }
}

//! Where a session came from: the transport it uses and the remote
//! address, for operators (see [`crate::router::admin`]).

use std::net::SocketAddr;

use super::Session;

/// The transport a session connected over and the address it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    /// `"websocket"`, `"quic"`, `"tcp"`, `"mqtt"`, `"osc"`, `"internal"`
    /// for a session the router opens for itself, or `"other"` for a
    /// transport given to [`Router::serve_on`](crate::Router::serve_on)
    /// that it does not recognise.
    pub transport: &'static str,
    /// The remote address, when the transport has one.
    pub addr: Option<SocketAddr>,
}

impl Peer {
    /// The label for connections accepted from a server of type `S`.
    pub(crate) fn transport_of<S>() -> &'static str {
        let name = std::any::type_name::<S>();
        if name.contains("WebSocket") {
            "websocket"
        } else if name.contains("Quic") {
            "quic"
        } else if name.contains("Tcp") {
            "tcp"
        } else {
            "other"
        }
    }
}

impl Session {
    /// Where this session came from, if the router recorded it. Sessions
    /// made by hand with [`Session::new`] have none.
    pub fn peer(&self) -> Option<Peer> {
        self.outbox.peer()
    }

    /// Record where this session came from. The first call wins.
    pub(crate) fn set_peer(&self, peer: Peer) {
        self.outbox.set_peer(peer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_labels_follow_the_server_type() {
        #[cfg(feature = "websocket")]
        assert_eq!(
            Peer::transport_of::<clasp_transport::WebSocketServer>(),
            "websocket"
        );
        assert_eq!(Peer::transport_of::<String>(), "other");
    }

    #[test]
    fn a_session_keeps_the_first_peer_it_is_given() {
        let session = Session::stub(None);
        assert_eq!(session.peer(), None);
        let first = Peer {
            transport: "websocket",
            addr: Some("10.0.0.2:5000".parse().unwrap()),
        };
        session.set_peer(first);
        session.set_peer(Peer {
            transport: "quic",
            addr: None,
        });
        assert_eq!(session.peer(), Some(first));
    }
}

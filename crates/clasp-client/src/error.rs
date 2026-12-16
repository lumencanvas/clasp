//! Client error types

use thiserror::Error;

pub type Result<T> = std::result::Result<T, ClientError>;

#[derive(Error, Debug)]
pub enum ClientError {
    #[error("connection failed: {0}")]
    ConnectionFailed(String),

    #[error("not connected")]
    NotConnected,

    #[error("already connected")]
    AlreadyConnected,

    #[error("send failed: {0}")]
    SendFailed(String),

    #[error("timeout")]
    Timeout,

    /// The router refused the token in answer to HELLO: 300 (unauthorized)
    /// or 302 (expired). The same token cannot succeed, so the client does
    /// not reconnect with it; get a new token and connect again.
    #[error("token refused ({code}): {message}")]
    TokenRefused { code: u16, message: String },

    #[error("protocol error: {0}")]
    Protocol(#[from] clasp_core::Error),

    #[error("transport error: {0}")]
    Transport(#[from] clasp_transport::TransportError),

    #[error("P2P not connected to peer: {0}")]
    P2PNotConnected(String),

    #[error("client error: {0}")]
    Other(String),
}

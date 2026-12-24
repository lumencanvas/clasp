//! An MQTT client connection: plain TCP, or TLS when the listener has a
//! certificate.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// Byte stream to one MQTT client.
pub(super) trait MqttIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> MqttIo for T {}

pub(super) type MqttStream = Box<dyn MqttIo>;

/// Refuse a CONNECT with `code`, and end the connection with `reason`.
pub(super) async fn refuse_connect(
    stream: &mut MqttStream,
    code: mqttbytes::v4::ConnectReturnCode,
    reason: &str,
) -> crate::error::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut buf = bytes::BytesMut::new();
    mqttbytes::v4::ConnAck {
        session_present: false,
        code,
    }
    .write(&mut buf)?;
    stream.write_all(&buf).await?;
    Err(crate::error::RouterError::Auth(reason.to_string()))
}

/// PUBACK a QoS 1 PUBLISH; nothing for QoS 0.
pub(super) async fn puback(
    stream: &mut MqttStream,
    publish: &mqttbytes::v4::Publish,
) -> crate::error::Result<()> {
    use tokio::io::AsyncWriteExt;
    if publish.qos == mqttbytes::QoS::AtLeastOnce {
        let mut buf = bytes::BytesMut::new();
        mqttbytes::v4::PubAck { pkid: publish.pkid }.write(&mut buf)?;
        stream.write_all(&buf).await?;
    }
    Ok(())
}

/// How long a client gets to finish the TLS handshake.
#[cfg_attr(not(feature = "mqtts"), allow(dead_code))]
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The listener's TLS acceptor, if it has one.
#[cfg(feature = "mqtts")]
pub(super) type Acceptor = Option<tokio_rustls::TlsAcceptor>;
#[cfg(not(feature = "mqtts"))]
pub(super) type Acceptor = Option<std::convert::Infallible>;

/// Wrap an accepted TCP connection, doing the TLS handshake if the listener
/// has TLS.
pub(super) async fn open(stream: TcpStream, acceptor: Acceptor) -> std::io::Result<MqttStream> {
    match acceptor {
        None => Ok(Box::new(stream)),
        #[cfg(feature = "mqtts")]
        Some(acceptor) => {
            let tls = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream))
                .await
                .map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "TLS handshake timed out")
                })??;
            Ok(Box::new(tls))
        }
        #[cfg(not(feature = "mqtts"))]
        Some(never) => match never {},
    }
}

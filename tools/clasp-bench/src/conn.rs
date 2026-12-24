//! One benchmark connection: TCP from a chosen local address, the
//! WebSocket upgrade (TLS for `wss://`), and the CLASP handshake.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clasp_core::{codec, HelloMessage, Message, PROTOCOL_VERSION};
use futures::{SinkExt, StreamExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The router, resolved once for every connection.
#[derive(Clone)]
pub struct Target {
    pub url: String,
    pub addr: SocketAddr,
    /// For `wss://`: the system's roots, or any certificate at all.
    tls: Option<Connector>,
}

impl Target {
    /// Resolve `url`. With `accept_invalid_certs`, a `wss://` router's
    /// certificate is not checked (a self-signed one on a test machine).
    pub async fn resolve(url: &str, accept_invalid_certs: bool) -> Result<Self> {
        let (rest, default_port) = if let Some(rest) = url.strip_prefix("wss://") {
            (rest, 443)
        } else if let Some(rest) = url.strip_prefix("ws://") {
            (rest, 80)
        } else {
            bail!("not a ws:// or wss:// URL: {url}");
        };
        let authority = rest.split('/').next().unwrap_or(rest);
        let host_port = if authority
            .rsplit_once(':')
            .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
            && !authority.ends_with(']')
        {
            authority.to_string()
        } else {
            format!("{authority}:{default_port}")
        };
        let addr = tokio::net::lookup_host(&host_port)
            .await
            .with_context(|| format!("resolving {host_port}"))?
            .next()
            .ok_or_else(|| anyhow!("{host_port} resolved to nothing"))?;
        let tls = if url.starts_with("wss://") {
            let connector = native_tls::TlsConnector::builder()
                .danger_accept_invalid_certs(accept_invalid_certs)
                .build()?;
            Some(Connector::NativeTls(connector))
        } else {
            None
        };
        Ok(Self {
            url: url.to_string(),
            addr,
            tls,
        })
    }
}

/// Why a connection attempt failed, coarse enough to count.
pub fn failure_kind(error: &anyhow::Error) -> String {
    let text = format!("{error:#}").to_lowercase();
    for (needle, kind) in [
        ("timed out", "timeout"),
        ("refused", "refused"),
        ("reset", "reset"),
        ("address not available", "no_local_port"),
        ("can't assign", "no_local_port"),
        ("too many open files", "fd_limit"),
        ("error message", "router_error"),
        ("closed", "closed"),
    ] {
        if text.contains(needle) {
            return kind.to_string();
        }
    }
    "other".to_string()
}

/// How a connection introduces itself in HELLO.
pub struct Hello<'a> {
    pub token: Option<&'a str>,
    pub name: String,
    /// Ask for an ACK to every SET, as clients older than 5.0 do.
    pub acks: bool,
    /// HELLO features besides `param`, `event` and `noack`.
    pub features: &'a [&'a str],
}

/// Connect, upgrade and complete HELLO / WELCOME within `timeout`.
pub async fn connect(
    target: &Target,
    local: Option<IpAddr>,
    hello: Hello<'_>,
    timeout: Duration,
) -> Result<Ws> {
    tokio::time::timeout(timeout, async {
        let socket = if target.addr.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        if let Some(ip) = local {
            socket.bind(SocketAddr::new(ip, 0))?;
        }
        let stream = socket.connect(target.addr).await?;
        stream.set_nodelay(true)?;
        let mut request = target.url.as_str().into_client_request()?;
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", HeaderValue::from_static("clasp"));
        let (mut ws, _) = tokio_tungstenite::client_async_tls_with_config(
            request,
            stream,
            None,
            target.tls.clone(),
        )
        .await?;
        let mut features = vec!["param".to_string(), "event".to_string()];
        if !hello.acks {
            features.push("noack".to_string());
        }
        features.extend(hello.features.iter().map(|f| f.to_string()));
        let hello = Message::Hello(HelloMessage {
            version: PROTOCOL_VERSION,
            name: hello.name,
            features,
            capabilities: None,
            token: hello.token.map(str::to_string),
        });
        send(&mut ws, &hello).await?;
        loop {
            match recv(&mut ws).await? {
                Some(Message::Welcome(_)) => return Ok(ws),
                Some(Message::Error(e)) => bail!("router error message {}: {}", e.code, e.message),
                Some(_) => continue,
                None => bail!("closed during the handshake"),
            }
        }
    })
    .await
    .map_err(|_| anyhow!("handshake timed out"))?
}

pub async fn send(ws: &mut Ws, message: &Message) -> Result<()> {
    let frame = codec::encode(message)?;
    ws.send(WsMessage::Binary(frame)).await?;
    Ok(())
}

/// The next CLASP message, or `None` once the connection is closed.
pub async fn recv(ws: &mut Ws) -> Result<Option<Message>> {
    while let Some(frame) = ws.next().await {
        match frame? {
            WsMessage::Binary(bytes) => return Ok(Some(codec::decode(&bytes)?.0)),
            WsMessage::Close(_) => return Ok(None),
            _ => continue,
        }
    }
    Ok(None)
}

/// Answer what the router expects an answer to. Returns whether `message`
/// was handled here.
pub async fn answer(ws: &mut Ws, message: &Message) -> Result<bool> {
    if matches!(message, Message::Ping) {
        send(ws, &Message::Pong).await?;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn urls_resolve_with_their_default_ports() {
        assert_eq!(
            Target::resolve("ws://127.0.0.1/x", false)
                .await
                .unwrap()
                .addr,
            "127.0.0.1:80".parse().unwrap()
        );
        assert_eq!(
            Target::resolve("wss://127.0.0.1:8443", true)
                .await
                .unwrap()
                .addr,
            "127.0.0.1:8443".parse().unwrap()
        );
        assert!(Target::resolve("http://127.0.0.1", false).await.is_err());
    }

    #[test]
    fn failures_are_grouped() {
        assert_eq!(failure_kind(&anyhow!("handshake timed out")), "timeout");
        assert_eq!(
            failure_kind(&anyhow!("Connection refused (os error 61)")),
            "refused"
        );
        assert_eq!(failure_kind(&anyhow!("weird")), "other");
    }
}

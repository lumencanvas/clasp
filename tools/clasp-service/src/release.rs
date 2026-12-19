//! Giving back a UDP port when its bridge is deleted.
//!
//! The OSC and Art-Net bridges wait in a receive, and see that they were
//! stopped only when a packet arrives. Until then the port stays taken, so
//! editing or restarting a connection failed with "Address already in use".
//! An empty datagram to the port ends the wait.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;

/// How long to wait for the port, in steps of [`STEP`].
const TRIES: u32 = 50;
const STEP: Duration = Duration::from_millis(20);

/// Wake the stopped bridge on `addr` and wait until the port is free (at
/// most a second). Does nothing for protocols that do not need it.
pub async fn udp_port(protocol: &str, addr: &str) {
    if !matches!(protocol, "osc" | "artnet") {
        return;
    }
    let Ok(bound) = addr.parse::<SocketAddr>() else {
        return;
    };
    if bound.port() == 0 {
        return;
    }
    let (local, ip): (SocketAddr, IpAddr) = match bound.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => {
            ((Ipv4Addr::LOCALHOST, 0).into(), Ipv4Addr::LOCALHOST.into())
        }
        IpAddr::V6(ip) if ip.is_unspecified() => {
            ((Ipv6Addr::LOCALHOST, 0).into(), Ipv6Addr::LOCALHOST.into())
        }
        ip => ((ip, 0).into(), ip),
    };
    for _ in 0..TRIES {
        if UdpSocket::bind(bound).await.is_ok() {
            return;
        }
        if let Ok(socket) = UdpSocket::bind(local).await {
            let _ = socket.send_to(&[], (ip, bound.port())).await;
        }
        tokio::time::sleep(STEP).await;
    }
}

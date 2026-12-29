//! The UDP socket a PubSub gateway listens on, and the multicast group it
//! joins. A group is joined on every IPv4 network this machine has, not
//! only the one the system routes the group to: a plant PC often has a
//! plant network and an office one, and the publishers are on the first.
//! Networks that come up later are joined when next checked. A metadata
//! request goes out on the network its writer was heard on.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tracing::debug;

/// How often the networks are looked at again for one to join.
const CHECK_EVERY: Duration = Duration::from_secs(30);

/// A socket on `at`'s port: a group's members on it, shared with others
/// listening there, or `at` itself.
pub(super) fn open(at: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let domain = if at.is_ipv4() {
        Domain::IPV4
    } else {
        Domain::IPV6
    };
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    let bind = if at.ip().is_multicast() {
        match at.ip() {
            IpAddr::V4(_) => SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), at.port()),
            IpAddr::V6(_) => SocketAddr::new(std::net::Ipv6Addr::UNSPECIFIED.into(), at.port()),
        }
    } else {
        at
    };
    socket.bind(&bind.into())?;
    if let IpAddr::V6(group) = at.ip() {
        if group.is_multicast() {
            socket.join_multicast_v6(&group, 0)?;
        }
    }
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

/// The socket for `at`, and for a multicast group its membership.
pub(super) fn listen(
    at: SocketAddr,
    interface: Option<Ipv4Addr>,
) -> std::io::Result<(UdpSocket, Option<Group>)> {
    let socket = open(at)?;
    let group = match at.ip() {
        IpAddr::V4(group) if group.is_multicast() => Some(Group::join(&socket, group, interface)?),
        _ => None,
    };
    Ok((socket, group))
}

/// An IPv4 multicast group's membership: on the one interface given, or
/// on every network.
pub(super) struct Group {
    group: Ipv4Addr,
    interface: Option<Ipv4Addr>,
    /// This machine's networks, by its address and netmask on each.
    networks: Vec<(Ipv4Addr, Ipv4Addr)>,
    joined: HashSet<Ipv4Addr>,
    checked: Instant,
}

impl Group {
    /// Joins `group` on `socket`: on `interface`, or on every network.
    pub(super) fn join(
        socket: &UdpSocket,
        group: Ipv4Addr,
        interface: Option<Ipv4Addr>,
    ) -> std::io::Result<Group> {
        let mut g = Group {
            group,
            interface,
            networks: Vec::new(),
            joined: HashSet::new(),
            checked: Instant::now(),
        };
        if let Some(interface) = interface {
            socket.join_multicast_v4(group, interface)?;
            socket2::SockRef::from(socket).set_multicast_if_v4(&interface)?;
            g.joined.insert(interface);
            return Ok(g);
        }
        g.join_new(socket);
        if g.joined.is_empty() {
            // No network to name: the one the system picks.
            socket.join_multicast_v4(group, Ipv4Addr::UNSPECIFIED)?;
            g.joined.insert(Ipv4Addr::UNSPECIFIED);
        }
        Ok(g)
    }

    /// Joins the group on networks not yet joined, when due.
    pub(super) fn check(&mut self, socket: &UdpSocket) {
        if self.interface.is_none() && self.checked.elapsed() >= CHECK_EVERY {
            self.checked = Instant::now();
            self.join_new(socket);
        }
    }

    fn join_new(&mut self, socket: &UdpSocket) {
        self.networks = networks();
        for &(ip, _) in &self.networks {
            if self.joined.contains(&ip) {
                continue;
            }
            // Two addresses on one interface: the second join fails.
            match socket.join_multicast_v4(self.group, ip) {
                Ok(()) => {
                    self.joined.insert(ip);
                }
                Err(e) => debug!("joining {} on {ip}: {e}", self.group),
            }
        }
    }

    /// The interface to send to the group on, to reach `peer`.
    pub(super) fn via(&self, peer: IpAddr) -> Option<Ipv4Addr> {
        self.interface.or_else(|| match peer {
            IpAddr::V4(peer) => network_of(&self.networks, peer),
            IpAddr::V6(_) => None,
        })
    }
}

/// This machine's IPv4 networks, by its address and netmask on each.
fn networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.netmask)),
            _ => None,
        })
        .collect()
}

/// Of `networks`, this machine's address on the one `peer` is on.
fn network_of(networks: &[(Ipv4Addr, Ipv4Addr)], peer: Ipv4Addr) -> Option<Ipv4Addr> {
    let on = |ip: Ipv4Addr, mask: Ipv4Addr| u32::from(ip) & u32::from(mask);
    networks
        .iter()
        .find(|&&(ip, mask)| on(ip, mask) == on(peer, mask))
        .map(|&(ip, _)| ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_is_reached_on_its_own_network() {
        let nets = [
            ("127.0.0.1".parse().unwrap(), "255.0.0.0".parse().unwrap()),
            ("10.1.2.3".parse().unwrap(), "255.255.0.0".parse().unwrap()),
            (
                "192.168.5.9".parse().unwrap(),
                "255.255.255.0".parse().unwrap(),
            ),
        ];
        let of = |p: &str| network_of(&nets, p.parse().unwrap()).map(|ip| ip.to_string());
        assert_eq!(of("10.1.99.7").as_deref(), Some("10.1.2.3"));
        assert_eq!(of("192.168.5.200").as_deref(), Some("192.168.5.9"));
        assert_eq!(of("127.0.0.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(of("172.16.0.1"), None);
    }

    #[tokio::test]
    async fn a_group_is_joined_on_every_network_or_the_one_given() {
        let socket = open("239.255.71.3:0".parse().unwrap()).unwrap();
        let every = Group::join(&socket, "239.255.71.3".parse().unwrap(), None).unwrap();
        assert!(!every.joined.is_empty());
        let socket = open("239.255.71.4:0".parse().unwrap()).unwrap();
        let one = Group::join(
            &socket,
            "239.255.71.4".parse().unwrap(),
            Some(Ipv4Addr::LOCALHOST),
        )
        .unwrap();
        assert_eq!(one.joined.len(), 1);
        assert_eq!(
            one.via("10.0.0.1".parse().unwrap()),
            Some(Ipv4Addr::LOCALHOST)
        );
    }
}

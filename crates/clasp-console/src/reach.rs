//! Where clients can reach this machine: its host name and the addresses of
//! its network interfaces. The Connect page fills these into the lines it
//! hands out, so a listener bound to `0.0.0.0` shows an address a device on
//! the network can use, not one it cannot.

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Reach {
    /// The machine's host name, such as `bench-pi`.
    pub host_name: Option<String>,
    /// Addresses of interfaces that are up, loopback last.
    pub addresses: Vec<String>,
}

pub fn reach() -> Reach {
    let mut addresses: Vec<(bool, String)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.ip().is_unspecified() && !link_local(&i.ip()))
        .map(|i| (i.is_loopback(), i.ip().to_string()))
        .collect();
    addresses.sort();
    addresses.dedup();
    Reach {
        host_name: host_name(),
        addresses: addresses.into_iter().map(|(_, a)| a).collect(),
    }
}

/// IPv6 link-local addresses need a zone to be used, and IPv4 ones are what
/// an interface gets when nothing gave it an address: neither helps a client.
fn link_local(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_link_local(),
        std::net::IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length, and gethostname
    // writes at most that many bytes.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(windows)]
fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok().filter(|n| !n.is_empty())
}

#[cfg(not(any(unix, windows)))]
fn host_name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_is_listed_after_the_network_addresses() {
        let reach = reach();
        if let Some(at) = reach.addresses.iter().position(|a| a == "127.0.0.1") {
            assert!(reach.addresses[at..]
                .iter()
                .all(|a| a.parse::<std::net::IpAddr>().unwrap().is_loopback()));
        }
    }

    #[test]
    fn link_local_addresses_are_left_out() {
        assert!(link_local(&"169.254.3.4".parse().unwrap()));
        assert!(link_local(&"fe80::1".parse().unwrap()));
        assert!(!link_local(&"192.168.1.20".parse().unwrap()));
    }
}

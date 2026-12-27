//! What stands in a bridge's way on this machine: an address another
//! program or bridge listens on, and start failures put in the bridge's
//! own terms rather than the system's.

use crate::Reach;

/// What failed, with the system's words for it.
enum Cause {
    InUse,
    NotMine,
    Denied,
    Missing,
    Refused,
    Other,
}

fn cause(why: &str) -> Cause {
    let why = why.to_ascii_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| why.contains(w));
    if any(&[
        "address already in use",
        "address in use",
        "os error 48)",
        "os error 98)",
        "os error 10048)",
    ]) {
        Cause::InUse
    } else if any(&[
        "cannot assign requested address",
        "os error 49)",
        "os error 99)",
        "os error 10049)",
    ]) {
        Cause::NotMine
    } else if any(&[
        "permission denied",
        "access is denied",
        "os error 13)",
        "os error 10013)",
    ]) {
        Cause::Denied
    } else if any(&["no such file", "not found", "os error 2)", "no such device"]) {
        Cause::Missing
    } else if any(&[
        "connection refused",
        "os error 61)",
        "os error 111)",
        "os error 10061)",
    ]) {
        Cause::Refused
    } else {
        Cause::Other
    }
}

/// The port of a listening address such as `udp 0.0.0.0:9000`.
fn port(listens: &str) -> Option<u16> {
    listens.rsplit(':').next()?.trim().parse().ok()
}

/// Why a bridge did not start, in terms of what it opens when the system's
/// words for it are known; the system's words otherwise.
pub fn explain(why: &str, reach: &Reach) -> String {
    let listens = reach.listens.as_deref();
    let device = reach.device.as_deref().filter(|d| !d.is_empty());
    let connects = reach.connects.as_deref();
    match (cause(why), listens, device, connects) {
        (Cause::InUse, Some(at), _, _) => {
            format!("{at} is taken: another program or bridge listens there")
        }
        (Cause::NotMine, Some(at), _, _) => format!("{at} is not an address of this machine"),
        (Cause::Denied, Some(at), _, _) if port(at).is_some_and(|p| p < 1024) => {
            format!("listening on {at} needs root, as its port is below 1024: pick one above 1023")
        }
        (Cause::Denied, _, Some(dev), _) => {
            format!(
                "no permission to open {dev}: on Linux, add the relay's user to the dialout group"
            )
        }
        (Cause::Missing, _, Some(dev), _) => format!("{dev} is not there: is it plugged in?"),
        (Cause::Refused, _, _, Some(to)) => format!("nothing answered at {to}: is it running?"),
        _ => why.to_string(),
    }
}

/// Whether the address `reach` listens on is taken now, tried the way a
/// bridge binds it and let go at once. `None` when it is free, when the
/// bridge listens nowhere, or when the address is not one to try (sACN's
/// shared port, a name that does not resolve).
pub fn port_taken(reach: &Reach) -> Option<String> {
    let listens = reach.listens.as_deref()?;
    let (transport, at) = listens.split_once(' ')?;
    let tried = match transport {
        "udp" if at.contains(':') => std::net::UdpSocket::bind(at).map(drop),
        "tcp" => std::net::TcpListener::bind(at).map(drop),
        _ => return None,
    };
    match tried {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Some(format!(
            "{listens} is taken now: another program or bridge listens there"
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listening(at: &str) -> Reach {
        Reach {
            listens: Some(at.to_string()),
            ..Reach::default()
        }
    }

    #[test]
    fn start_failures_say_what_the_bridge_opens() {
        let osc = listening("udp 127.0.0.1:9000");
        let raw = "starting the bridge: connection failed: Address already in use (os error 48)";
        assert_eq!(
            explain(raw, &osc),
            "udp 127.0.0.1:9000 is taken: another program or bridge listens there"
        );
        let low = listening("tcp 0.0.0.0:80");
        assert!(explain("Permission denied (os error 13)", &low).contains("below 1024"));
        let dmx = Reach {
            device: Some("/dev/ttyUSB0".into()),
            ..Reach::default()
        };
        assert_eq!(
            explain("DMX: No such file or directory (os error 2)", &dmx),
            "/dev/ttyUSB0 is not there: is it plugged in?"
        );
        assert!(explain("Permission denied (os error 13)", &dmx).contains("dialout"));
        let mqtt = Reach {
            connects: Some("broker.local:1883".into()),
            ..Reach::default()
        };
        assert!(explain("Connection refused (os error 61)", &mqtt)
            .starts_with("nothing answered at broker.local:1883"));
        // Unknown words, or words that do not fit what it opens, stay as given.
        assert_eq!(explain("frame too large", &osc), "frame too large");
        assert_eq!(
            explain("Connection refused (os error 61)", &osc),
            "Connection refused (os error 61)"
        );
    }

    #[test]
    fn a_held_port_is_taken_and_a_free_one_is_not() {
        let held = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = held.local_addr().unwrap();
        assert!(port_taken(&listening(&format!("udp {at}"))).is_some());
        drop(held);
        assert!(port_taken(&listening(&format!("udp {at}"))).is_none());

        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = held.local_addr().unwrap();
        assert!(port_taken(&listening(&format!("tcp {at}"))).is_some());

        // Not tried: sACN's shared port, a device, nothing at all.
        assert!(port_taken(&listening("udp 5568")).is_none());
        assert!(port_taken(&Reach::default()).is_none());
    }
}

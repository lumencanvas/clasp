//! Serial ports a USB DMX interface may be on, described so a person can
//! pick theirs: USB ports first, with what the device says it is.

use super::DmxBridge;
use crate::{BridgeError, Result};

/// A serial port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// Its path, such as `/dev/ttyUSB0`, `/dev/cu.usbserial-EN1234` or `COM3`.
    pub path: String,
    /// For a USB port, what the device reports: product, maker and ids,
    /// such as `DMX USB PRO, ENTTEC (0403:6001)`.
    pub usb: Option<String>,
}

impl DmxBridge {
    /// Serial ports, USB ones first, since a DMX interface is on one. On
    /// macOS each port is listed once, as its `cu.` path, the one to open.
    pub fn describe_ports() -> Result<Vec<PortInfo>> {
        let ports = serialport::available_ports()
            .map_err(|e| BridgeError::Other(format!("Cannot list serial ports: {}", e)))?;
        Ok(order(
            ports
                .into_iter()
                .map(|p| {
                    let usb = match p.port_type {
                        serialport::SerialPortType::UsbPort(u) => Some(usb_words(
                            u.product.as_deref(),
                            u.manufacturer.as_deref(),
                            u.vid,
                            u.pid,
                        )),
                        _ => None,
                    };
                    PortInfo {
                        path: p.port_name,
                        usb,
                    }
                })
                .collect(),
        ))
    }
}

fn usb_words(product: Option<&str>, maker: Option<&str>, vid: u16, pid: u16) -> String {
    let ids = format!("{vid:04x}:{pid:04x}");
    let named: Vec<&str> = [product, maker]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if named.is_empty() {
        format!("USB {ids}")
    } else {
        format!("{} ({ids})", named.join(", "))
    }
}

/// USB first, each group in name order; a `/dev/tty.` port left out when
/// its `/dev/cu.` twin is listed.
fn order(mut ports: Vec<PortInfo>) -> Vec<PortInfo> {
    let paths: std::collections::HashSet<String> = ports.iter().map(|p| p.path.clone()).collect();
    ports.retain(|p| match p.path.strip_prefix("/dev/tty.") {
        Some(rest) => !paths.contains(&format!("/dev/cu.{rest}")),
        None => true,
    });
    ports.sort_by(|a, b| {
        a.usb
            .is_none()
            .cmp(&b.usb.is_none())
            .then_with(|| a.path.cmp(&b.path))
    });
    ports.dedup_by(|a, b| a.path == b.path);
    ports
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(path: &str, usb: Option<&str>) -> PortInfo {
        PortInfo {
            path: path.into(),
            usb: usb.map(Into::into),
        }
    }

    #[test]
    fn usb_ports_come_first_and_mac_twins_are_listed_once() {
        let found = order(vec![
            port("/dev/tty.Bluetooth-Incoming-Port", None),
            port("/dev/cu.Bluetooth-Incoming-Port", None),
            port(
                "/dev/tty.usbserial-EN1",
                Some("DMX USB PRO, ENTTEC (0403:6001)"),
            ),
            port(
                "/dev/cu.usbserial-EN1",
                Some("DMX USB PRO, ENTTEC (0403:6001)"),
            ),
            port("/dev/ttyS0", None),
        ]);
        let paths: Vec<_> = found.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/dev/cu.usbserial-EN1",
                "/dev/cu.Bluetooth-Incoming-Port",
                "/dev/ttyS0"
            ]
        );
    }

    #[test]
    fn a_usb_port_says_what_it_is() {
        assert_eq!(
            usb_words(Some("DMX USB PRO"), Some("ENTTEC"), 0x0403, 0x6001),
            "DMX USB PRO, ENTTEC (0403:6001)"
        );
        assert_eq!(usb_words(None, Some(" "), 0x0403, 0x6001), "USB 0403:6001");
    }
}

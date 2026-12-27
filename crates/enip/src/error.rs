//! What goes wrong, in words a controls engineer knows.

use std::fmt;
use std::time::Duration;

/// Why a request, or the connection, failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The network failed: the device cannot be reached, or the
    /// connection dropped.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The device did not answer in time.
    #[error("no answer from the device within {0:?}")]
    Timeout(Duration),
    /// The device refused the EtherNet/IP session, or a message on it: the
    /// status of its encapsulation header.
    #[error("{}", session_text(*.0))]
    Session(u32),
    /// The controller refused the CIP connection (Forward Open).
    #[error("the controller refused the connection: {0}")]
    Refused(Status),
    /// The controller refused the request.
    #[error("{0}")]
    Rejected(Status),
    /// The request cannot be made: a tag name that is not one, a value
    /// the tag cannot take.
    #[error("{0}")]
    Invalid(String),
    /// The device answered with something that is not EtherNet/IP, or not
    /// an answer to the request.
    #[error("the device's answer is not EtherNet/IP: {0}")]
    Protocol(String),
    /// An earlier request failed partway, so the connection's state is
    /// unknown: connect again.
    #[error("the connection failed earlier; connect again")]
    Closed,
}

impl Error {
    /// The CIP status, when the controller refused.
    pub fn status(&self) -> Option<&Status> {
        match self {
            Error::Refused(status) | Error::Rejected(status) => Some(status),
            _ => None,
        }
    }

    /// Whether the connection is unusable after this: the network, a
    /// timeout, a garbled answer. A refusal leaves it working.
    pub fn is_link(&self) -> bool {
        matches!(
            self,
            Error::Io(_)
                | Error::Timeout(_)
                | Error::Session(_)
                | Error::Protocol(_)
                | Error::Closed
        )
    }
}

fn session_text(status: u32) -> String {
    match status {
        0x0001 => "the device does not take this EtherNet/IP command (0x0001)".into(),
        0x0002 => "the device has no memory free for the request (0x0002)".into(),
        0x0003 => "the device found the request malformed (0x0003)".into(),
        0x0064 => "the device does not know the session (0x0064): connect again".into(),
        0x0065 => "the device found the message's length wrong (0x0065)".into(),
        0x0069 => "the device does not speak this EtherNet/IP version (0x0069)".into(),
        n => format!("the device refused the message (encapsulation status 0x{n:04X})"),
    }
}

/// A CIP status: whether the controller did what was asked, and if not,
/// why. `general` is the general status, `extended` any extended status
/// words after it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Status {
    pub general: u8,
    pub extended: Vec<u16>,
}

impl Status {
    pub const SUCCESS: u8 = 0x00;
    pub const CONNECTION_FAILURE: u8 = 0x01;
    pub const RESOURCE_UNAVAILABLE: u8 = 0x02;
    pub const INVALID_PARAMETER_VALUE: u8 = 0x03;
    pub const PATH_SEGMENT_ERROR: u8 = 0x04;
    pub const PATH_DESTINATION_UNKNOWN: u8 = 0x05;
    pub const PARTIAL_TRANSFER: u8 = 0x06;
    pub const CONNECTION_LOST: u8 = 0x07;
    pub const SERVICE_NOT_SUPPORTED: u8 = 0x08;
    pub const OBJECT_STATE_CONFLICT: u8 = 0x0C;
    pub const PRIVILEGE_VIOLATION: u8 = 0x0F;
    pub const DEVICE_STATE_CONFLICT: u8 = 0x10;
    pub const REPLY_TOO_LARGE: u8 = 0x11;
    pub const NOT_ENOUGH_DATA: u8 = 0x13;
    pub const TOO_MUCH_DATA: u8 = 0x15;
    pub const EMBEDDED_SERVICE_ERROR: u8 = 0x1E;
    pub const GENERAL_ERROR: u8 = 0xFF;

    /// The connection is not known to the controller (it timed out).
    pub const CONNECTION_NOT_FOUND: u16 = 0x0107;
    /// The controller does not take a connection this size.
    pub const INVALID_CONNECTION_SIZE: u16 = 0x0109;
    /// The controller has no connections free.
    pub const OUT_OF_CONNECTIONS: u16 = 0x0113;
    /// The target of the route has no connections free.
    pub const TARGET_OUT_OF_CONNECTIONS: u16 = 0x011A;
    /// Nothing answered at the end of the route.
    pub const UNCONNECTED_TIMEOUT: u16 = 0x0204;
    /// The route names a port the module does not have.
    pub const PORT_NOT_AVAILABLE: u16 = 0x0311;
    /// Nothing is at the route's slot or address.
    pub const LINK_ADDRESS_NOT_VALID: u16 = 0x0312;
    /// Logix: the write's type is not the tag's.
    pub const TYPE_MISMATCH: u16 = 0x2107;

    pub fn new(general: u8) -> Status {
        Status {
            general,
            extended: Vec::new(),
        }
    }

    pub fn with(general: u8, extended: u16) -> Status {
        Status {
            general,
            extended: vec![extended],
        }
    }

    pub fn is_ok(&self) -> bool {
        self.general == Self::SUCCESS
    }

    /// The first extended status word.
    pub fn ext(&self) -> Option<u16> {
        self.extended.first().copied()
    }

    /// Whether the route to the controller is what failed: a wrong slot,
    /// port or address.
    pub fn is_route(&self) -> bool {
        self.general == Self::CONNECTION_FAILURE
            && matches!(self.ext(), Some(0x0204 | 0x0311 | 0x0312 | 0x0315 | 0x0316))
    }

    fn code(&self) -> String {
        match self.ext() {
            Some(ext) => format!("0x{:02X} 0x{ext:04X}", self.general),
            None => format!("0x{:02X}", self.general),
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        let text = match (self.general, self.ext()) {
            (0x00, _) => "done",
            (0x01, Some(0x0100)) => "the controller has this connection open already",
            (0x01, Some(0x0106)) => "another client owns the connection",
            (0x01, Some(0x0107)) => "the controller no longer knows the connection",
            (0x01, Some(0x0109)) => "the controller does not take a connection this size",
            (0x01, Some(0x0113 | 0x011A)) => {
                "the controller has no connections free: close other clients, or use unconnected messaging"
            }
            (0x01, Some(0x0203)) => "the connection timed out",
            (0x01, Some(0x0204)) => "no answer through the route: check the slot, or the route",
            (0x01, Some(0x0311)) => "the route names a port the module does not have: check the route",
            (0x01, Some(0x0312)) => "nothing is at that slot or address: check the slot, or the route",
            (0x01, Some(0x0315 | 0x0316)) => "the route is not valid: check the route",
            (0x01, _) => "the connection failed",
            (0x02, _) => "the controller has no resources free for it",
            (0x03, _) => "a value in the request is not valid",
            (0x04, _) => {
                "no such tag: check its name, with Program:Name. before a program's tag"
            }
            (0x05, _) => "no such tag or element: check the name and any array index",
            (0x06, _) => "only part of the data came",
            (0x07, _) => "the connection was lost",
            (0x08, _) => "the controller does not take this request",
            (0x0C, _) => "the controller cannot do it in its present state",
            (0x0F, _) => "the tag's External Access does not allow it",
            (0x10, _) => "the controller cannot do it in its present mode",
            (0x11, _) => "the answer would be bigger than the controller sends",
            (0x13, _) => "the request carried too little data for the tag",
            (0x15, _) => "the request carried too much data for the tag",
            (0x1E, _) => "some requests of the batch failed",
            (0xFF, Some(0x2104)) => "past the end of the tag",
            (0xFF, Some(0x2105)) => "more elements than the tag has",
            (0xFF, Some(0x2107)) => "the value's type is not the tag's",
            _ => "the controller refused it",
        };
        write!(f, "{text} ({code})")
    }
}

impl std::error::Error for Status {}

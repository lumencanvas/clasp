//! What goes wrong, in words a PLC programmer knows.

use std::fmt;
use std::time::Duration;

/// Why a request, or the connection, failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The network failed: the PLC cannot be reached, or the connection
    /// dropped.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The PLC did not answer in time.
    #[error("no answer from the PLC within {0:?}")]
    Timeout(Duration),
    /// The PLC would not open the connection: most often the rack and
    /// slot (or the TSAPs) are not the CPU's.
    #[error(
        "the PLC refused the connection ({0}): check the rack and slot (rack 0, slot 1 for an \
         S7-1200 or S7-1500, slot 2 for an S7-300) or the TSAPs"
    )]
    Refused(String),
    /// The PLC refused the whole request.
    #[error("{0}")]
    Rejected(HeaderError),
    /// The PLC refused one item; the other items of the request may have
    /// gone through. Only the calls for a single item return it.
    #[error("{0}")]
    Item(ItemError),
    /// The request cannot be made: an empty read, a bit number over 7.
    #[error("{0}")]
    Invalid(String),
    /// The PLC answered with something that is not S7comm, or not an
    /// answer to the request.
    #[error("the PLC's answer is not S7comm: {0}")]
    Protocol(String),
    /// An earlier request failed partway, so the connection's state is
    /// unknown: connect again.
    #[error("the connection failed earlier; connect again")]
    Closed,
}

/// Why the PLC refused a whole request: the error class and code in its
/// answer's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderError {
    pub class: u8,
    pub code: u8,
}

impl HeaderError {
    /// The class and code as one number, as Siemens documents them
    /// (`0x8104`).
    pub fn number(self) -> u16 {
        u16::from_be_bytes([self.class, self.code])
    }
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.number();
        match n {
            0x8104 => write!(
                f,
                "the PLC does not take this request (0x8104): on an S7-1200 or S7-1500, permit \
                 PUT/GET communication from remote partners in the CPU's protection settings"
            ),
            0x8500 => write!(f, "the request is bigger than the PLC takes (0x8500)"),
            0x8304 => write!(f, "the PLC has no resources free for the request (0x8304)"),
            0xD602 | 0xD604 | 0xD605 => write!(
                f,
                "the PLC's protection refuses it (0x{n:04X}): check its protection level"
            ),
            _ => write!(f, "the PLC refused the request (error 0x{n:04X})"),
        }
    }
}

impl std::error::Error for HeaderError {}

/// Why the PLC refused one item of a request: its return code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemError {
    pub code: u8,
}

impl ItemError {
    pub const HARDWARE_FAULT: u8 = 0x01;
    pub const ACCESS_DENIED: u8 = 0x03;
    pub const OUT_OF_RANGE: u8 = 0x05;
    pub const TYPE_NOT_SUPPORTED: u8 = 0x06;
    pub const SIZE_MISMATCH: u8 = 0x07;
    pub const NO_SUCH_OBJECT: u8 = 0x0A;
}

impl fmt::Display for ItemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Self::HARDWARE_FAULT => f.write_str("the PLC reports a hardware fault"),
            Self::ACCESS_DENIED => f.write_str("the PLC does not allow access to it"),
            Self::OUT_OF_RANGE => f.write_str(
                "out of range: past the end of the area or data block, or a data block with \
                 optimized block access, which PUT/GET cannot reach (turn it off in the block's \
                 attributes)",
            ),
            Self::TYPE_NOT_SUPPORTED => f.write_str("the PLC does not take this data type there"),
            Self::SIZE_MISMATCH => f.write_str("the size does not match what the PLC holds there"),
            Self::NO_SUCH_OBJECT => f.write_str("no such object: the data block does not exist"),
            code => write!(f, "the PLC refused it (return code 0x{code:02X})"),
        }
    }
}

impl std::error::Error for ItemError {}

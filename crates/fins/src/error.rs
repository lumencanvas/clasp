//! What goes wrong, in words a PLC programmer knows.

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
    #[error(
        "no answer from the PLC within {0:?}: check the address and port (9600), and over UDP \
         the node numbers"
    )]
    Timeout(Duration),
    /// The PLC refused the request with this end code (the main and sub
    /// response codes, without the flag bits).
    #[error("{}", refused(*.0))]
    Refused(u16),
    /// The PLC refused the FINS/TCP connection with this error code.
    #[error("{}", tcp_refused(*.0))]
    TcpRefused(u32),
    /// The request cannot be made: no points, too many, an area without
    /// bits.
    #[error("{0}")]
    Invalid(String),
    /// The PLC answered with something that is not a FINS answer to the
    /// request.
    #[error("the PLC's answer is not FINS: {0}")]
    Protocol(String),
    /// An earlier request failed partway, so the connection's state is
    /// unknown: connect again.
    #[error("the connection failed earlier; connect again")]
    Closed,
}

impl Error {
    /// The end code, when the PLC refused the request.
    pub fn end_code(&self) -> Option<u16> {
        match self {
            Error::Refused(code) => Some(*code),
            _ => None,
        }
    }
}

/// An end code with what it most often means.
fn refused(code: u16) -> String {
    let meaning = match code {
        0x0001 => "the service was canceled",
        0x0101..=0x0106 => "this node is not on the network, or its node number is in use",
        0x0201..=0x0205 => "the PLC's node is not on the network, or did not answer in time",
        0x0301..=0x0304 => "the communications unit failed",
        0x0401 => "the CPU does not take this command",
        0x0402 => "this model or version does not take this command",
        0x0501..=0x0504 => "the routing tables do not reach the PLC",
        0x1001 | 0x1002 => "the request is too long or too short",
        0x1003 => "the number of items does not match the data",
        0x1101 => "the CPU does not have this memory area",
        0x1103 => "the address is past the end of the area",
        0x1104 => "the request runs past the end of the area",
        0x110B => "more items than one request takes",
        0x2101 => "the area is read only",
        0x2102 => "the area is protected: check the PLC's write protection",
        0x2201 | 0x2202 => "not possible in the CPU's present mode (writes in RUN may be off)",
        0x2203..=0x2205 => "the CPU is in program mode, or the unit is busy",
        0x2502 => "a memory error in the CPU",
        0x3001 => "no access right: another device holds it",
        _ => "",
    };
    if meaning.is_empty() {
        format!("the PLC refused the request (end code 0x{code:04X})")
    } else {
        format!("the PLC refused the request (end code 0x{code:04X}): {meaning}")
    }
}

/// A FINS/TCP error code with what it means.
fn tcp_refused(code: u32) -> String {
    let meaning = match code {
        0x01 => "the header is not FINS",
        0x02 => "the data is too long",
        0x03 => "the command is not supported",
        0x20 => "all of its connections are in use",
        0x21 => "this node is already connected",
        0x22 => "this node's address is protected",
        0x23 => "this node's number is out of range",
        0x24 => "this node's number is the PLC's own",
        0x25 => "all node numbers are in use",
        _ => "",
    };
    if meaning.is_empty() {
        format!("the PLC refused the FINS/TCP connection (error 0x{code:02X})")
    } else {
        format!("the PLC refused the FINS/TCP connection (error 0x{code:02X}): {meaning}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_codes_say_what_they_mean() {
        let e = Error::Refused(0x1103);
        assert_eq!(e.end_code(), Some(0x1103));
        assert!(e.to_string().contains("0x1103"));
        assert!(e.to_string().contains("past the end"));
        assert!(Error::Refused(0x7777)
            .to_string()
            .ends_with("(end code 0x7777)"));
        assert!(Error::TcpRefused(0x20).to_string().contains("in use"));
    }
}

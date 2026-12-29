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
    /// The PLC did not answer in time. A PLC set for the other code
    /// (binary or ASCII) does not answer at all.
    #[error(
        "no answer from the PLC within {0:?}: check that its Ethernet settings open this port \
         for MC protocol, with the same code (binary or ASCII) and frame"
    )]
    Timeout(Duration),
    /// The PLC refused the request with this end code.
    #[error("{}", refused(*.0))]
    Refused(u16),
    /// The request cannot be made: no points, too many, a device the
    /// series does not reach.
    #[error("{0}")]
    Invalid(String),
    /// The PLC answered with something that is not an MC protocol answer
    /// to the request.
    #[error("the PLC's answer is not MC protocol: {0}")]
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
        0xC050 => "the request has characters that are not ASCII hex",
        0xC051..=0xC054 => "more points than one request takes",
        0xC056 => "the request runs past the device's last point",
        0xC058 | 0xC061 => "the request's length does not match its data",
        0xC059 => "the CPU or module does not take this command",
        0xC05B => "the CPU cannot read or write this device",
        0xC05C => "the request does not fit the device (a bit request to a word device?)",
        0xC05F => "the request cannot go to the target CPU",
        0xC060 => "the bit data is not 0 or 1",
        0x4030 => "the CPU does not have this device",
        0x4031 => "the device number is past the CPU's range for it",
        _ => "",
    };
    if meaning.is_empty() {
        format!("the PLC refused the request (end code 0x{code:04X})")
    } else {
        format!("the PLC refused the request (end code 0x{code:04X}): {meaning}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_codes_say_what_they_mean() {
        let e = Error::Refused(0xC056);
        assert_eq!(e.end_code(), Some(0xC056));
        assert!(e.to_string().contains("0xC056"));
        assert!(e.to_string().contains("last point"));
        assert!(Error::Refused(0x1234)
            .to_string()
            .ends_with("(end code 0x1234)"));
    }
}

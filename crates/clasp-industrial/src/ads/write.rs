//! Writing a point: to a symbol where it is now, by a handle the PLC
//! gives for its name, so a download that moved it since it was looked up
//! cannot put the value in another variable's place.

use ads::symbol::Handle;
use ads::Device;

use super::symbols::{self, code};

/// What came of a write.
pub(super) enum Written {
    Done,
    /// The program changed since the point was looked up: look again and
    /// encode the value for what the symbol is now.
    Moved,
    /// The PLC refused it, with its code.
    Refused(u32),
}

/// Write `bytes` to the symbol `name`, or to `group:offset` for a point
/// with no name. `known` is the symbol version the point was looked up at.
pub(super) fn write(
    device: Device<'_>,
    name: Option<&str>,
    known: Option<u8>,
    (group, offset): (u32, u32),
    bytes: &[u8],
) -> ads::Result<Written> {
    let Some(name) = name else {
        return outcome(device.write(group, offset, bytes));
    };
    if let Some(known) = known {
        let mut version = [0u8; 1];
        let (group, offset, _) = symbols::VERSION;
        match device.read(group, offset, &mut version) {
            Ok(1) if version[0] != known => return Ok(Written::Moved),
            Ok(_) => {}
            // A PLC that does not keep a version: the handle is enough.
            Err(e) if code(&e).is_some() => {}
            Err(e) => return Err(e),
        }
    }
    match Handle::new(device, name) {
        // Released when dropped.
        Ok(handle) => outcome(handle.write(bytes)),
        Err(e) => outcome(Err(e)),
    }
}

/// A refusal of the request kept apart from a failed connection.
fn outcome(result: ads::Result<()>) -> ads::Result<Written> {
    match result {
        Ok(()) => Ok(Written::Done),
        Err(e) => match code(&e) {
            Some(0x711) => Ok(Written::Moved),
            Some(code) if (0x700..0x740).contains(&code) => Ok(Written::Refused(code)),
            _ => Err(e),
        },
    }
}

/// What the PLC meant by refusing a write with `code`.
pub(super) fn refusal(code: u32) -> String {
    symbols::said(code).map_or_else(
        || {
            let text = ads::errors::ADS_ERRORS
                .iter()
                .find(|(c, _)| *c == code)
                .map_or("refused", |(_, text)| text);
            format!("the PLC refused it: {text} ({code:#x})")
        },
        str::to_string,
    )
}

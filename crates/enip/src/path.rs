//! Tag names and routes, as the CIP paths that carry them.

use std::fmt;

use crate::error::Error;

/// The longest name one symbolic segment carries.
const LONGEST: usize = 255;
/// The highest bit of the widest integer, a LINT.
const HIGHEST_BIT: u8 = 63;

/// A tag's name, ready to send: `Speed`, `Line1.Motor[2].Amps`,
/// `Grid[1,4]`, `Program:MainProgram.Count`, or `Flags.3` for bit 3 of
/// the integer `Flags`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TagPath {
    name: String,
    segments: Vec<u8>,
    bit: Option<u8>,
}

/// The most bytes a CIP path holds: its length goes in one byte, in
/// 16-bit words.
pub(crate) const MOST_PATH: usize = 510;

impl TagPath {
    pub fn parse(name: &str) -> Result<TagPath, Error> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("a tag needs a name".into()));
        }
        let invalid = |why: String| Error::Invalid(format!("`{name}` is not a tag's name: {why}"));
        let parts: Vec<&str> = name.split('.').collect();
        let mut segments = Vec::new();
        let mut bit = None;
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            if i > 0 && last && !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) {
                let n: u8 = part
                    .parse()
                    .ok()
                    .filter(|n| *n <= HIGHEST_BIT)
                    .ok_or_else(|| invalid(format!("bit {part} is past {HIGHEST_BIT}")))?;
                bit = Some(n);
                break;
            }
            let (ident, indexes) = match part.find('[') {
                Some(open) => {
                    let inner = part[open + 1..]
                        .strip_suffix(']')
                        .ok_or_else(|| invalid(format!("`{part}` has no closing ]")))?;
                    let indexes = inner
                        .split(',')
                        .map(|n| n.trim().parse::<u32>())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|_| invalid(format!("`[{inner}]` is not an index")))?;
                    if indexes.len() > 3 {
                        return Err(invalid("an array has at most 3 dimensions".into()));
                    }
                    (&part[..open], indexes)
                }
                None => (*part, Vec::new()),
            };
            check_ident(ident, i == 0).map_err(invalid)?;
            if ident.len() > 255 {
                return Err(invalid("a part of a name is up to 255 characters".into()));
            }
            symbolic(&mut segments, ident);
            for index in indexes {
                element(&mut segments, index);
            }
        }
        if segments.len() > MOST_PATH {
            return Err(invalid(format!(
                "it is past the {MOST_PATH} bytes a CIP path holds"
            )));
        }
        Ok(TagPath {
            name: name.to_string(),
            segments,
            bit,
        })
    }

    /// The name as given.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The bit of the tag it names, if it names one.
    pub fn bit(&self) -> Option<u8> {
        self.bit
    }

    /// The CIP path, without the bit (which CIP does not address).
    pub fn segments(&self) -> &[u8] {
        &self.segments
    }
}

impl fmt::Display for TagPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// A name, as Logix takes one: a letter or `_` first, then letters,
/// digits and `_`. The first part of a tag's name may hold colons, as
/// `Program:MainProgram` and module tags such as `Local:1:I` do.
fn check_ident(ident: &str, first: bool) -> Result<(), String> {
    let mut chars = ident.chars();
    match chars.next() {
        None => return Err("a part of it is empty".into()),
        Some(c) if !(c.is_ascii_alphabetic() || c == '_') => {
            return Err(format!("`{ident}` does not start with a letter or _"))
        }
        _ => {}
    }
    if let Some(c) = chars.find(|&c| !(c.is_ascii_alphanumeric() || c == '_' || first && c == ':'))
    {
        return Err(format!("{c:?} is not taken in a name"));
    }
    if ident.len() > LONGEST {
        return Err(format!("a name is at most {LONGEST} characters"));
    }
    Ok(())
}

/// An ANSI extended symbolic segment.
pub(crate) fn symbolic(out: &mut Vec<u8>, name: &str) {
    out.push(0x91);
    out.push(name.len() as u8);
    out.extend_from_slice(name.as_bytes());
    if name.len() % 2 == 1 {
        out.push(0);
    }
}

/// A member ID segment for an array index.
fn element(out: &mut Vec<u8>, index: u32) {
    if let Ok(index) = u8::try_from(index) {
        out.extend_from_slice(&[0x28, index]);
    } else if let Ok(index) = u16::try_from(index) {
        out.extend_from_slice(&[0x29, 0]);
        out.extend_from_slice(&index.to_le_bytes());
    } else {
        out.extend_from_slice(&[0x2A, 0]);
        out.extend_from_slice(&index.to_le_bytes());
    }
}

/// A logical segment naming an instance: 8, 16 or 32 bits wide.
pub(crate) fn instance(out: &mut Vec<u8>, instance: u32) {
    if let Ok(n) = u8::try_from(instance) {
        out.extend_from_slice(&[0x24, n]);
    } else if let Ok(n) = u16::try_from(instance) {
        out.extend_from_slice(&[0x25, 0]);
        out.extend_from_slice(&n.to_le_bytes());
    } else {
        out.extend_from_slice(&[0x26, 0]);
        out.extend_from_slice(&instance.to_le_bytes());
    }
}

/// The way from the Ethernet module the session is with to the
/// controller: CIP port segments, written as port and link pairs, such as
/// `1,0` (the backplane, slot 0) or `1,2,2,10.0.0.9,1,0` (to a module in
/// slot 2, out of its Ethernet port to 10.0.0.9, then its slot 0).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Route {
    text: String,
    segments: Vec<u8>,
}

impl Route {
    /// No route: the device the session is with answers itself, as a
    /// Micro800 or a module's own objects do.
    pub fn direct() -> Route {
        Route::default()
    }

    /// Over the backplane to `slot`: slot 0 for a CompactLogix, the CPU's
    /// slot in a ControlLogix chassis.
    pub fn backplane(slot: u8) -> Route {
        Route {
            text: format!("1,{slot}"),
            segments: vec![0x01, slot],
        }
    }

    pub fn parse(text: &str) -> Result<Route, Error> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(Route::direct());
        }
        let invalid = |why: &str| Error::Invalid(format!("`{text}` is not a route: {why}"));
        let parts: Vec<&str> = text.split(',').map(str::trim).collect();
        if parts.len() % 2 == 1 {
            return Err(invalid("it is pairs of a port and a slot or address"));
        }
        let mut segments = Vec::new();
        for pair in parts.chunks(2) {
            let port: u8 = pair[0]
                .parse()
                .ok()
                .filter(|p| (1..=14).contains(p))
                .ok_or_else(|| invalid("a port is a number from 1 to 14"))?;
            let link = pair[1];
            if link.bytes().all(|b| b.is_ascii_digit()) && !link.is_empty() {
                let slot: u8 = link
                    .parse()
                    .map_err(|_| invalid("a slot is a number up to 255"))?;
                segments.extend_from_slice(&[port, slot]);
            } else {
                if link.is_empty() || link.len() > 255 || !link.is_ascii() {
                    return Err(invalid("an address is up to 255 ASCII characters"));
                }
                segments.extend_from_slice(&[0x10 | port, link.len() as u8]);
                segments.extend_from_slice(link.as_bytes());
                if link.len() % 2 == 1 {
                    segments.push(0);
                }
            }
        }
        if segments.len() > MOST_PATH {
            return Err(invalid("it is past the 510 bytes a CIP route holds"));
        }
        Ok(Route {
            text: parts.join(","),
            segments,
        })
    }

    pub fn is_direct(&self) -> bool {
        self.segments.is_empty()
    }

    pub(crate) fn segments(&self) -> &[u8] {
        &self.segments
    }
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_direct() {
            f.write_str("direct")
        } else {
            f.write_str(&self.text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_name_becomes_symbolic_and_element_segments() {
        let path = TagPath::parse("Motor[2].Amps").unwrap();
        assert_eq!(
            path.segments(),
            &[0x91, 5, b'M', b'o', b't', b'o', b'r', 0, 0x28, 2, 0x91, 4, b'A', b'm', b'p', b's']
        );
        assert_eq!(path.bit(), None);
        let grid = TagPath::parse("G[1,300,70000]").unwrap();
        assert_eq!(
            grid.segments(),
            &[0x91, 1, b'G', 0, 0x28, 1, 0x29, 0, 0x2C, 0x01, 0x2A, 0, 0x70, 0x11, 0x01, 0]
        );
    }

    #[test]
    fn a_program_tag_and_a_module_tag() {
        let path = TagPath::parse("Program:Main.Count").unwrap();
        assert_eq!(&path.segments()[..2], &[0x91, 12]);
        assert_eq!(&path.segments()[2..14], b"Program:Main");
        assert_eq!(&path.segments()[14..16], &[0x91, 5]);
        assert!(TagPath::parse("Local:1:I.Data[0]").is_ok());
        // A colon only in the first part.
        assert!(TagPath::parse("Motor.A:B").is_err());
    }

    #[test]
    fn a_number_at_the_end_is_a_bit() {
        let path = TagPath::parse("Flags.31").unwrap();
        assert_eq!(path.bit(), Some(31));
        assert_eq!(path.segments(), &[0x91, 5, b'F', b'l', b'a', b'g', b's', 0]);
        assert_eq!(TagPath::parse("Arr[3].7").unwrap().bit(), Some(7));
        assert!(TagPath::parse("Flags.64").is_err());
        assert!(TagPath::parse("Flags.3.Name").is_err());
        assert!(TagPath::parse("7").is_err());
    }

    #[test]
    fn names_that_are_not_names() {
        for bad in [
            "",
            " ",
            "Speed.",
            ".Speed",
            "1Speed",
            "Sp eed",
            "A[1",
            "A[x]",
            "A[1,2,3,4]",
        ] {
            assert!(TagPath::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn routes() {
        assert!(Route::parse("").unwrap().is_direct());
        assert_eq!(Route::parse("1, 0").unwrap(), Route::backplane(0));
        assert_eq!(Route::backplane(3).to_string(), "1,3");
        let far = Route::parse("1,2,2,10.0.0.9,1,0").unwrap();
        assert_eq!(
            far.segments(),
            &[1, 2, 0x12, 8, b'1', b'0', b'.', b'0', b'.', b'0', b'.', b'9', 1, 0]
        );
        let odd = Route::parse("2,10.0.0.10").unwrap();
        assert_eq!(odd.segments().len() % 2, 0);
        for bad in ["1", "0,1", "15,1", "1,256", "1,0,2"] {
            assert!(Route::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_path_past_what_cip_holds_is_refused() {
        let long = vec!["Abc"; 200].join(".");
        let why = TagPath::parse(&long).unwrap_err().to_string();
        assert!(why.contains("510 bytes"), "{why}");
        let name = "A".repeat(256);
        assert!(TagPath::parse(&name).is_err());
        let route = vec!["1,0"; 300].join(",");
        assert!(Route::parse(&route).is_err());
        assert!(TagPath::parse(&vec!["Abc"; 20].join(".")).is_ok());
    }
}

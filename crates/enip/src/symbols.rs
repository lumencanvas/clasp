//! The controller's tag list, and the structures (UDTs, strings, timers)
//! its tags are made of.

use std::fmt;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::cip::{service, SYMBOL_CLASS, TEMPLATE_CLASS};
use crate::client::Client;
use crate::data::Type;
use crate::error::{Error, Status};
use crate::path::{self, TagPath};

/// Attributes asked of each tag: its name, its type and its array
/// dimensions.
const SYMBOL_ATTRIBUTES: [u8; 8] = [3, 0, 1, 0, 2, 0, 8, 0];
/// Attributes asked of a template: the size of its definition in 32-bit
/// words, the bytes of a value, its members, its handle.
const TEMPLATE_ATTRIBUTES: [u8; 10] = [4, 0, 4, 0, 5, 0, 2, 0, 1, 0];
/// Logix's own reckoning of how much of a template definition to read:
/// its size in words, times 4, less this.
const TEMPLATE_SLACK: u32 = 23;
/// The most bytes a template definition may hold: a structure's member
/// list, far smaller on any controller.
const MOST_TEMPLATE: u32 = 4 << 20;

/// One of the controller's tags, as its tag list gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// Its name; a program's tags as `Program:Name.Tag`.
    pub name: String,
    pub ty: SymbolType,
    /// The length of each array dimension, none for a tag that is not an
    /// array.
    pub dims: Vec<u32>,
    /// Its instance in the Symbol class.
    pub instance: u32,
}

impl Symbol {
    /// The program's name, when this is a program's entry: list its tags
    /// with [`Client::program_tags`].
    pub fn program(&self) -> Option<&str> {
        self.name.strip_prefix("Program:")
    }
}

/// A tag's or a member's type word: an atomic type or a structure's
/// template, the number of array dimensions, and whether the tag is the
/// controller's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SymbolType(pub u16);

impl SymbolType {
    pub fn is_struct(self) -> bool {
        self.0 & 0x8000 != 0
    }

    /// The template that describes the structure, for
    /// [`Client::template`].
    pub fn template(self) -> Option<u16> {
        self.is_struct().then_some(self.0 & 0x0FFF)
    }

    pub fn atomic(self) -> Option<Type> {
        (!self.is_struct()).then(|| Type::from_code(self.0 & 0x00FF))
    }

    /// Array dimensions, 0 to 3.
    pub fn dimensions(self) -> u8 {
        ((self.0 >> 13) & 0x03) as u8
    }

    pub fn is_system(self) -> bool {
        self.0 & 0x1000 != 0
    }
}

impl fmt::Display for SymbolType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.atomic(), self.template()) {
            (Some(ty), _) => write!(f, "{ty}"),
            (_, Some(id)) => write!(f, "struct (template {id})"),
            _ => f.write_str("unknown"),
        }
    }
}

/// A structure's layout, as the controller describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub id: u16,
    /// Such as `STRING`, `TIMER` or a UDT's name.
    pub name: String,
    /// The handle a read of a value of it gives.
    pub handle: u16,
    /// Bytes a value of it takes.
    pub size: u32,
    pub members: Vec<Member>,
}

impl Template {
    /// The characters a string type holds: Logix's STRING (82), or one
    /// made like it, a DINT `LEN` and a SINT array `DATA`.
    pub fn string_capacity(&self) -> Option<usize> {
        let shown: Vec<&Member> = self.members.iter().filter(|m| !m.hidden()).collect();
        match shown[..] {
            [len, data]
                if len.name.eq_ignore_ascii_case("LEN")
                    && len.ty.atomic() == Some(Type::Dint)
                    && data.name.eq_ignore_ascii_case("DATA")
                    && data.ty.atomic() == Some(Type::Sint) =>
            {
                data.array_len().map(usize::from)
            }
            _ => None,
        }
    }
}

/// A member of a structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub ty: SymbolType,
    /// An array's length, or a BOOL's bit in its host byte.
    pub info: u16,
    /// Its byte in the structure's value.
    pub offset: u32,
}

impl Member {
    /// Whether Logix hides it: the bytes BOOL members are packed in.
    pub fn hidden(&self) -> bool {
        self.name.starts_with("ZZZZZZZZZZ") || self.name.starts_with("__")
    }

    /// The bit of a BOOL member.
    pub fn bit(&self) -> Option<u8> {
        (self.ty.atomic() == Some(Type::Bool) && self.ty.dimensions() == 0)
            .then_some(self.info as u8)
    }

    /// The length of an array member.
    pub fn array_len(&self) -> Option<u16> {
        (self.ty.dimensions() > 0).then_some(self.info)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    /// The controller's tags, and its programs (as `Program:Name`, see
    /// [`Symbol::program`]), without its own system tags.
    pub async fn tags(&mut self) -> Result<Vec<Symbol>, Error> {
        self.symbols(None).await
    }

    /// The tags of one program, named as `Program:Name.Tag`.
    pub async fn program_tags(&mut self, program: &str) -> Result<Vec<Symbol>, Error> {
        let program = program.strip_prefix("Program:").unwrap_or(program);
        self.symbols(Some(program)).await
    }

    async fn symbols(&mut self, program: Option<&str>) -> Result<Vec<Symbol>, Error> {
        let scope = match program {
            Some(name) => TagPath::parse(&format!("Program:{name}"))?
                .segments()
                .to_vec(),
            None => Vec::new(),
        };
        let mut out = Vec::new();
        let mut next = 0u32;
        loop {
            let mut at = scope.clone();
            at.extend_from_slice(&[0x20, SYMBOL_CLASS]);
            path::instance(&mut at, next);
            let answer = self
                .request(
                    service::GET_INSTANCE_ATTRIBUTE_LIST,
                    &at,
                    &SYMBOL_ATTRIBUTES,
                )
                .await?;
            let more = match answer.status.general {
                Status::SUCCESS => false,
                Status::PARTIAL_TRANSFER => true,
                _ => return Err(Error::Rejected(answer.status)),
            };
            let found = parse_symbols(&answer.data)?;
            let last = found.last().map(|s| s.instance);
            for mut symbol in found {
                // Logix marks a program's entry as its own; it is kept, as
                // the way to the program's tags.
                let own = symbol.ty.is_system() || symbol.name.starts_with("__");
                if own && !(program.is_none() && symbol.name.starts_with("Program:")) {
                    continue;
                }
                if let Some(name) = program {
                    symbol.name = format!("Program:{name}.{}", symbol.name);
                }
                out.push(symbol);
            }
            if !more {
                return Ok(out);
            }
            match last {
                Some(last) if last >= next && last < u32::MAX => next = last + 1,
                _ => return Err(Error::Protocol("a tag list that does not move on".into())),
            }
        }
    }

    /// The layout of the structure template `id` describes, as a
    /// [`SymbolType::template`] gives it.
    pub async fn template(&mut self, id: u16) -> Result<Template, Error> {
        let mut at = vec![0x20, TEMPLATE_CLASS];
        path::instance(&mut at, u32::from(id));
        let answer = self
            .request(service::GET_ATTRIBUTE_LIST, &at, &TEMPLATE_ATTRIBUTES)
            .await?;
        if !answer.status.is_ok() {
            return Err(Error::Rejected(answer.status));
        }
        let [words, size, members, handle] = template_attributes(&answer.data)?;
        // The words come from the device: a size past reason is refused,
        // not multiplied past what a u32 holds or set aside up front.
        let total = words
            .checked_mul(4)
            .and_then(|bytes| bytes.checked_sub(TEMPLATE_SLACK))
            .filter(|bytes| *bytes <= MOST_TEMPLATE)
            .ok_or_else(|| Error::Protocol(format!("a template of {words} words")))?
            as usize;
        let mut definition = Vec::with_capacity(total);
        while definition.len() < total {
            let ask = u16::try_from(total - definition.len()).unwrap_or(u16::MAX);
            let mut data = (definition.len() as u32).to_le_bytes().to_vec();
            data.extend_from_slice(&ask.to_le_bytes());
            let answer = self.request(service::READ_TAG, &at, &data).await?;
            let more = match answer.status.general {
                Status::SUCCESS => false,
                Status::PARTIAL_TRANSFER => true,
                _ => return Err(Error::Rejected(answer.status)),
            };
            if answer.data.is_empty() && more {
                return Err(Error::Protocol("a template piece with no data".into()));
            }
            definition.extend_from_slice(&answer.data);
            if !more {
                break;
            }
        }
        parse_template(id, handle as u16, size, members as usize, &definition)
    }
}

fn cut(what: &str) -> Error {
    Error::Protocol(format!("{what} cut short"))
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The entries of a Get Instance Attribute List reply: instance, name,
/// type, dimensions.
pub(crate) fn parse_symbols(data: &[u8]) -> Result<Vec<Symbol>, Error> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let instance = u32_at(data, at).ok_or_else(|| cut("a tag list entry"))?;
        let len = usize::from(u16_at(data, at + 4).ok_or_else(|| cut("a tag list entry"))?);
        let name = data
            .get(at + 6..at + 6 + len)
            .ok_or_else(|| cut("a tag's name"))?;
        at += 6 + len;
        let ty = u16_at(data, at).ok_or_else(|| cut("a tag's type"))?;
        let mut dims = Vec::new();
        for d in 0..3 {
            let n = u32_at(data, at + 2 + 4 * d).ok_or_else(|| cut("a tag's dimensions"))?;
            if n > 0 {
                dims.push(n);
            }
        }
        at += 2 + 12;
        out.push(Symbol {
            name: name.iter().map(|&b| char::from(b)).collect(),
            ty: SymbolType(ty),
            dims,
            instance,
        });
    }
    Ok(out)
}

/// The definition size, value size, member count and handle in a
/// template's Get Attribute List reply.
fn template_attributes(data: &[u8]) -> Result<[u32; 4], Error> {
    let count = u16_at(data, 0).ok_or_else(|| cut("a template's attributes"))?;
    let mut found = [None; 4];
    let mut at = 2;
    for _ in 0..count {
        let id = u16_at(data, at).ok_or_else(|| cut("a template's attributes"))?;
        let status = u16_at(data, at + 2).ok_or_else(|| cut("a template's attributes"))?;
        if status != 0 {
            return Err(Error::Protocol(format!(
                "the controller has no template attribute {id} (status 0x{status:04X})"
            )));
        }
        at += 4;
        let (slot, width) = match id {
            4 => (0, 4),
            5 => (1, 4),
            2 => (2, 2),
            1 => (3, 2),
            _ => {
                return Err(Error::Protocol(format!(
                    "template attribute {id}, not asked for"
                )))
            }
        };
        let value = if width == 4 {
            u32_at(data, at)
        } else {
            u16_at(data, at).map(u32::from)
        };
        found[slot] = Some(value.ok_or_else(|| cut("a template's attributes"))?);
        at += width;
    }
    match found {
        [Some(a), Some(b), Some(c), Some(d)] => Ok([a, b, c, d]),
        _ => Err(Error::Protocol(
            "a template's attributes, some missing".into(),
        )),
    }
}

/// A template definition: 8 bytes for each member (its info, type and
/// offset), then the template's name to a `;`, then each member's name,
/// all ending in a NUL.
pub(crate) fn parse_template(
    id: u16,
    handle: u16,
    size: u32,
    count: usize,
    definition: &[u8],
) -> Result<Template, Error> {
    let entries = definition
        .get(..8 * count)
        .ok_or_else(|| cut("a template's members"))?;
    let mut names = definition[8 * count..]
        .split(|&b| b == 0)
        .map(|b| b.iter().map(|&c| char::from(c)).collect::<String>());
    let name = names.next().unwrap_or_default();
    let name = name.split(';').next().unwrap_or_default().to_string();
    let members = entries
        .as_chunks::<8>()
        .0
        .iter()
        .map(|e| Member {
            info: u16::from_le_bytes([e[0], e[1]]),
            ty: SymbolType(u16::from_le_bytes([e[2], e[3]])),
            offset: u32::from_le_bytes([e[4], e[5], e[6], e[7]]),
            name: names.next().unwrap_or_default(),
        })
        .collect();
    Ok(Template {
        id,
        name,
        handle,
        size,
        members,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(instance: u32, name: &str, ty: u16, dims: [u32; 3]) -> Vec<u8> {
        let mut out = instance.to_le_bytes().to_vec();
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&ty.to_le_bytes());
        for d in dims {
            out.extend_from_slice(&d.to_le_bytes());
        }
        out
    }

    #[test]
    fn a_tag_list_reads() {
        let mut data = entry(1, "Speed", 0x00CA, [0; 3]);
        data.extend(entry(7, "Recipe", 0xA000 | 0x123, [10, 0, 0]));
        let found = parse_symbols(&data).unwrap();
        assert_eq!(found[0].name, "Speed");
        assert_eq!(found[0].ty.atomic(), Some(Type::Real));
        assert_eq!(found[1].ty.template(), Some(0x123));
        assert_eq!(found[1].ty.dimensions(), 1);
        assert_eq!(found[1].dims, vec![10]);
        assert!(parse_symbols(&data[..data.len() - 1]).is_err());
    }

    #[test]
    fn a_template_reads() {
        let mut def = Vec::new();
        for (info, ty, offset) in [(0u16, 0x00C4u16, 0u32), (82, 0x20C2, 4)] {
            def.extend_from_slice(&info.to_le_bytes());
            def.extend_from_slice(&ty.to_le_bytes());
            def.extend_from_slice(&offset.to_le_bytes());
        }
        def.extend_from_slice(b"STRING;n\0LEN\0DATA\0");
        let t = parse_template(5, 0x0FCE, 88, 2, &def).unwrap();
        assert_eq!(t.name, "STRING");
        assert_eq!(t.members[1].name, "DATA");
        assert_eq!(t.members[1].array_len(), Some(82));
        assert_eq!(t.string_capacity(), Some(82));
        assert!(parse_template(5, 0, 88, 3, &def[..20]).is_err());
    }

    #[test]
    fn bool_members_are_bits_of_a_hidden_byte() {
        let host = Member {
            name: "ZZZZZZZZZZMotor0".into(),
            ty: SymbolType(0x00C2),
            info: 0,
            offset: 0,
        };
        let run = Member {
            name: "Run".into(),
            ty: SymbolType(0x00C1),
            info: 3,
            offset: 0,
        };
        assert!(host.hidden());
        assert_eq!(run.bit(), Some(3));
        assert_eq!(run.array_len(), None);
    }

    #[test]
    fn template_attributes_in_any_order() {
        let mut data = 4u16.to_le_bytes().to_vec();
        for (id, value) in [(1u16, 0x0FCEu32), (2, 2), (4, 30), (5, 88)] {
            data.extend_from_slice(&id.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            if id <= 2 {
                data.extend_from_slice(&(value as u16).to_le_bytes());
            } else {
                data.extend_from_slice(&value.to_le_bytes());
            }
        }
        assert_eq!(template_attributes(&data).unwrap(), [30, 88, 2, 0x0FCE]);
        assert!(template_attributes(&data[..10]).is_err());
    }
}

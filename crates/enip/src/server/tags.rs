//! The controller's tags: what they hold, how structures are laid out,
//! and where a path lands in them.

use crate::client::Identity;
use crate::data::{Type, Value, STRING_HANDLE, STRING_SIZE};
use crate::error::Status;

/// What a tag, an element or a member is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ty {
    Atomic(Type),
    /// A structure, by its template's ID.
    Struct(u16),
}

pub(crate) struct Field {
    pub name: String,
    pub ty: Ty,
    pub offset: u32,
    /// Elements of an array member; 0 for one that is not.
    pub len: u32,
    pub bit: Option<u8>,
    pub hidden: bool,
}

/// A structure's template.
pub(crate) struct Layout {
    pub id: u16,
    pub name: String,
    pub handle: u16,
    pub size: u32,
    pub align: u32,
    pub fields: Vec<Field>,
}

pub(crate) struct Tag {
    pub name: String,
    pub ty: Ty,
    pub dims: Vec<u32>,
    pub data: Vec<u8>,
    pub read_only: bool,
}

pub(crate) struct State {
    pub tags: Vec<Tag>,
    pub layouts: Vec<Layout>,
    pub identity: Identity,
}

/// A part of a request's path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seg {
    Name(String),
    Index(u32),
    Class(u16),
    Instance(u32),
}

/// The segments of a path, or `None` when one is not of a kind a
/// controller takes.
pub(crate) fn segments(path: &[u8]) -> Option<Vec<Seg>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(path.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(path.get(i..i + 4)?.try_into().ok()?));
    let mut out = Vec::new();
    let mut at = 0;
    while at < path.len() {
        let (seg, used) = match path[at] {
            0x91 => {
                let len = usize::from(*path.get(at + 1)?);
                let name = path.get(at + 2..at + 2 + len)?;
                let name = name.iter().map(|&b| char::from(b)).collect();
                (Seg::Name(name), 2 + len + len % 2)
            }
            0x28 => (Seg::Index(u32::from(*path.get(at + 1)?)), 2),
            0x29 => (Seg::Index(u32::from(u16_at(at + 2)?)), 4),
            0x2A => (Seg::Index(u32_at(at + 2)?), 6),
            0x20 => (Seg::Class(u16::from(*path.get(at + 1)?)), 2),
            0x21 => (Seg::Class(u16_at(at + 2)?), 4),
            0x24 => (Seg::Instance(u32::from(*path.get(at + 1)?)), 2),
            0x25 => (Seg::Instance(u32::from(u16_at(at + 2)?)), 4),
            0x26 => (Seg::Instance(u32_at(at + 2)?), 6),
            _ => return None,
        };
        out.push(seg);
        at += used;
    }
    Some(out)
}

/// Where a path lands: in tag `tag`, `count` elements of `elem` bytes
/// each from byte `offset`, or one BOOL member's bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub tag: usize,
    pub ty: Ty,
    pub offset: usize,
    pub elem: usize,
    pub count: usize,
    pub bit: Option<u8>,
}

fn status(general: u8) -> Status {
    Status::new(general)
}

fn align_up(n: u32, to: u32) -> u32 {
    n.div_ceil(to) * to
}

/// A handle for a structure, as Logix gives one from its definition.
fn handle_of(name: &str) -> u16 {
    let hash = name.bytes().fold(0x811C_9DC5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    match (hash ^ (hash >> 16)) as u16 {
        STRING_HANDLE => STRING_HANDLE ^ 1,
        handle => handle,
    }
}

impl State {
    pub fn layout(&self, id: u16) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.id == id)
    }

    pub fn size_of(&self, ty: Ty) -> usize {
        match ty {
            Ty::Atomic(t) => t.size().unwrap_or(0),
            Ty::Struct(id) => self.layout(id).map_or(0, |l| l.size as usize),
        }
    }

    fn align_of(&self, ty: Ty) -> u32 {
        match ty {
            Ty::Atomic(t) => t.size().unwrap_or(1) as u32,
            Ty::Struct(id) => self.layout(id).map_or(4, |l| l.align),
        }
    }

    /// The type word of a tag or member: its type, and its array
    /// dimensions.
    pub fn type_word(ty: Ty, dims: usize) -> u16 {
        let base = match ty {
            Ty::Atomic(t) => t.code(),
            Ty::Struct(id) => 0x8000 | id,
        };
        base | ((dims.min(3) as u16) << 13)
    }

    /// The type a reply gives: its code, and a structure's handle.
    pub fn typed(&self, ty: Ty) -> Vec<u8> {
        match ty {
            Ty::Atomic(t) => t.code().to_le_bytes().to_vec(),
            Ty::Struct(id) => {
                let mut out = crate::data::STRUCT.to_le_bytes().to_vec();
                out.extend_from_slice(&self.layout(id).map_or(0, |l| l.handle).to_le_bytes());
                out
            }
        }
    }

    /// The template of a string holding `capacity` characters.
    pub fn string_layout(&mut self, capacity: usize) -> u16 {
        let name = if capacity == STRING_SIZE - 6 {
            "STRING".to_string()
        } else {
            format!("STRING{capacity}")
        };
        if let Some(l) = self.layouts.iter().find(|l| l.name == name) {
            return l.id;
        }
        let handle = if name == "STRING" {
            STRING_HANDLE
        } else {
            handle_of(&name)
        };
        let size = if name == "STRING" {
            STRING_SIZE as u32
        } else {
            align_up(4 + capacity as u32, 4)
        };
        let fields = vec![
            Field::plain("LEN", Ty::Atomic(Type::Dint), 0, 0),
            Field::plain("DATA", Ty::Atomic(Type::Sint), 4, capacity as u32),
        ];
        self.add_layout(name, handle, size, 4, fields)
    }

    fn add_layout(
        &mut self,
        name: String,
        handle: u16,
        size: u32,
        align: u32,
        fields: Vec<Field>,
    ) -> u16 {
        let id = 0x100 + self.layouts.len() as u16;
        self.layouts.push(Layout {
            id,
            name,
            handle,
            size,
            align,
            fields,
        });
        id
    }

    /// The template of `udt`, laid out as Logix does: each member at its
    /// own alignment, BOOLs packed eight to a hidden byte, the whole
    /// padded to its widest member.
    pub fn udt_layout(&mut self, udt: &super::Udt) -> u16 {
        if let Some(l) = self.layouts.iter().find(|l| l.name == udt.name) {
            return l.id;
        }
        let mut fields = Vec::new();
        let mut offset = 0u32;
        let mut align = 4u32;
        let mut host: Option<(u32, u8)> = None;
        for (name, part) in &udt.members {
            if let super::Part::Bool = part {
                match host {
                    Some((at, bit)) if bit < 8 => {
                        fields.push(Field::bit(name, at, bit));
                        host = Some((at, bit + 1));
                    }
                    _ => {
                        let mut byte = Field::plain(
                            &format!("ZZZZZZZZZZ{}{offset}", udt.name),
                            Ty::Atomic(Type::Sint),
                            offset,
                            0,
                        );
                        byte.hidden = true;
                        fields.push(byte);
                        fields.push(Field::bit(name, offset, 0));
                        host = Some((offset, 1));
                        offset += 1;
                    }
                }
                continue;
            }
            host = None;
            let (ty, len) = match part {
                super::Part::Bool => unreachable!("handled above"),
                super::Part::Atomic(t) => (Ty::Atomic(*t), 0),
                super::Part::Array(t, n) => (Ty::Atomic(*t), *n),
                super::Part::Text(capacity) => (Ty::Struct(self.string_layout(*capacity)), 0),
                super::Part::Struct(inner) => (Ty::Struct(self.udt_layout(inner)), 0),
            };
            let at = self.align_of(ty);
            align = align.max(at);
            offset = align_up(offset, at);
            fields.push(Field::plain(name, ty, offset, len));
            offset += self.size_of(ty) as u32 * len.max(1);
        }
        let size = align_up(offset.max(1), align);
        let name = udt.name.clone();
        self.add_layout(name.clone(), handle_of(&name), size, align, fields)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.tags
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// Where `segs` land, or the status a controller gives for a path
    /// that names nothing it has.
    pub fn resolve(&self, segs: &[Seg]) -> Result<Place, Status> {
        let mut segs = segs.iter().peekable();
        let Some(Seg::Name(first)) = segs.next() else {
            return Err(status(Status::PATH_SEGMENT_ERROR));
        };
        let name = if first.len() > 8 && first[..8].eq_ignore_ascii_case("program:") {
            match segs.next() {
                Some(Seg::Name(tag)) => format!("{first}.{tag}"),
                _ => return Err(status(Status::PATH_SEGMENT_ERROR)),
            }
        } else {
            first.clone()
        };
        let index = self
            .find(&name)
            .ok_or_else(|| status(Status::PATH_SEGMENT_ERROR))?;
        let tag = &self.tags[index];
        let (mut ty, mut dims, mut offset, mut count, mut bit) =
            (tag.ty, tag.dims.clone(), 0, 1, None);
        while let Some(seg) = segs.next() {
            match seg {
                Seg::Index(n) if !dims.is_empty() => {
                    let mut at = vec![*n];
                    while at.len() < dims.len() {
                        match segs.peek() {
                            Some(Seg::Index(n)) => {
                                at.push(*n);
                                segs.next();
                            }
                            _ => return Err(status(Status::PATH_SEGMENT_ERROR)),
                        }
                    }
                    if at.iter().zip(&dims).any(|(i, d)| i >= d) {
                        return Err(status(Status::PATH_DESTINATION_UNKNOWN));
                    }
                    let flat = at
                        .iter()
                        .zip(&dims)
                        .fold(0usize, |f, (i, d)| f * *d as usize + *i as usize);
                    let total: usize = dims.iter().map(|d| *d as usize).product();
                    offset += flat * self.size_of(ty);
                    count = total - flat;
                    dims.clear();
                }
                Seg::Name(member) if dims.is_empty() => {
                    let Ty::Struct(id) = ty else {
                        return Err(status(Status::PATH_SEGMENT_ERROR));
                    };
                    let field = self
                        .layout(id)
                        .and_then(|l| {
                            l.fields
                                .iter()
                                .find(|f| !f.hidden && f.name.eq_ignore_ascii_case(member))
                        })
                        .ok_or_else(|| status(Status::PATH_SEGMENT_ERROR))?;
                    offset += field.offset as usize;
                    ty = field.ty;
                    bit = field.bit;
                    count = 1;
                    if field.len > 0 {
                        dims = vec![field.len];
                    }
                }
                _ => return Err(status(Status::PATH_SEGMENT_ERROR)),
            }
        }
        if !dims.is_empty() {
            count = dims.iter().map(|d| *d as usize).product();
        }
        let elem = if bit.is_some() { 1 } else { self.size_of(ty) };
        Ok(Place {
            tag: index,
            ty,
            offset,
            elem,
            count,
            bit,
        })
    }

    /// `n` elements at `place`: its type as a reply gives it, and the
    /// bytes.
    pub fn read(&self, place: &Place, n: usize) -> Result<(Vec<u8>, Vec<u8>), Status> {
        if n == 0 || n > place.count {
            return Err(Status::with(Status::GENERAL_ERROR, 0x2105));
        }
        let data = &self.tags[place.tag].data;
        let bytes = match place.bit {
            Some(bit) => vec![(data[place.offset] >> bit) & 1],
            None => data[place.offset..place.offset + n * place.elem].to_vec(),
        };
        Ok((self.typed(place.ty), bytes))
    }

    /// Check a write of `n` elements of the type `code` and `handle` name
    /// at `place`.
    pub fn check_write(
        &self,
        place: &Place,
        code: u16,
        handle: Option<u16>,
        n: usize,
    ) -> Result<(), Status> {
        if self.tags[place.tag].read_only {
            return Err(status(Status::PRIVILEGE_VIOLATION));
        }
        if self.typed(place.ty) != typed_bytes(code, handle) {
            return Err(Status::with(Status::GENERAL_ERROR, Status::TYPE_MISMATCH));
        }
        if n == 0 || n > place.count {
            return Err(Status::with(Status::GENERAL_ERROR, 0x2105));
        }
        Ok(())
    }

    /// Put `bytes` at byte `from` of what `place` names.
    pub fn put(&mut self, place: &Place, from: usize, bytes: &[u8]) {
        let data = &mut self.tags[place.tag].data;
        match place.bit {
            Some(bit) => {
                let mask = 1u8 << bit;
                if bytes.first().is_some_and(|b| *b != 0) {
                    data[place.offset] |= mask;
                } else {
                    data[place.offset] &= !mask;
                }
            }
            None => {
                let at = place.offset + from;
                data[at..at + bytes.len()].copy_from_slice(bytes);
            }
        }
    }

    /// The value at `place`, as a client reads it.
    pub fn value(&self, place: &Place) -> Option<Value> {
        let (_, data) = self.read(place, 1).ok()?;
        let ty = match place.ty {
            Ty::Atomic(t) => t,
            Ty::Struct(id) => Type::Struct(self.layout(id)?.handle),
        };
        Value::decode(ty, &data).ok()
    }
}

fn typed_bytes(code: u16, handle: Option<u16>) -> Vec<u8> {
    let mut out = code.to_le_bytes().to_vec();
    if let Some(handle) = handle {
        out.extend_from_slice(&handle.to_le_bytes());
    }
    out
}

impl Field {
    fn plain(name: &str, ty: Ty, offset: u32, len: u32) -> Field {
        Field {
            name: name.to_string(),
            ty,
            offset,
            len,
            bit: None,
            hidden: false,
        }
    }

    fn bit(name: &str, offset: u32, bit: u8) -> Field {
        Field {
            bit: Some(bit),
            ..Field::plain(name, Ty::Atomic(Type::Bool), offset, 0)
        }
    }
}

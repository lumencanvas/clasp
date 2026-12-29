//! The controller's answers to CIP requests: the Logix tag services,
//! Multiple Service Packet, its identity, its tag list and its
//! templates.

use super::tags::{segments, Place, Seg, State, Ty};
use crate::cip::{self, service, SYMBOL_CLASS, TEMPLATE_CLASS};
use crate::data::STRUCT;
use crate::error::Status;

const ATTRIBUTE_NOT_SUPPORTED: u8 = 0x14;
/// The type word Logix gives a program's entry in the tag list.
const PROGRAM_TYPE: u16 = 0x1068;

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// A request's service, path and data.
pub(crate) fn split(message: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let code = *message.first()?;
    let words = usize::from(*message.get(1)?);
    let path = message.get(2..2 + 2 * words)?;
    Some((code, path, &message[2 + 2 * words..]))
}

fn not_enough(code: u8) -> Vec<u8> {
    cip::reply(code, &Status::new(Status::NOT_ENOUGH_DATA), &[])
}

/// Answer `message` as the controller, in replies of at most `limit`
/// bytes. `batches` is whether Multiple Service Packet is taken.
pub(crate) fn answer(state: &mut State, message: &[u8], limit: usize, batches: bool) -> Vec<u8> {
    let Some((code, path, data)) = split(message) else {
        return not_enough(message.first().copied().unwrap_or(0));
    };
    let refuse = |general: u8| cip::reply(code, &Status::new(general), &[]);
    let Some(segs) = segments(path) else {
        return refuse(Status::PATH_SEGMENT_ERROR);
    };
    match (code, segs.as_slice()) {
        (service::MULTIPLE_SERVICE_PACKET, [Seg::Class(2), Seg::Instance(1)]) if batches => {
            multiple(state, data, limit)
        }
        (service::GET_ATTRIBUTES_ALL, [Seg::Class(1), Seg::Instance(1)]) => {
            cip::reply(code, &Status::default(), &state.identity.encode())
        }
        (service::GET_INSTANCE_ATTRIBUTE_LIST, [.., Seg::Class(c), Seg::Instance(_)])
            if *c == u16::from(SYMBOL_CLASS) =>
        {
            symbols(state, &segs, data, limit)
        }
        (service::GET_ATTRIBUTE_LIST, [Seg::Class(c), Seg::Instance(id)])
            if *c == u16::from(TEMPLATE_CLASS) =>
        {
            template_attributes(state, *id, data)
        }
        (service::READ_TAG, [Seg::Class(c), Seg::Instance(id)])
            if *c == u16::from(TEMPLATE_CLASS) =>
        {
            template_read(state, *id, data, limit)
        }
        (_, [Seg::Name(_), ..]) => tag_service(state, code, &segs, data, limit),
        (_, [Seg::Class(_), ..]) => refuse(Status::SERVICE_NOT_SUPPORTED),
        _ => refuse(Status::PATH_DESTINATION_UNKNOWN),
    }
}

fn tag_service(state: &mut State, code: u8, segs: &[Seg], data: &[u8], limit: usize) -> Vec<u8> {
    let result = state.resolve(segs).and_then(|place| match code {
        service::READ_TAG => read(state, &place, code, data, false, limit),
        service::READ_FRAGMENTED => read(state, &place, code, data, true, limit),
        service::WRITE_TAG => write(state, &place, code, data, false),
        service::WRITE_FRAGMENTED => write(state, &place, code, data, true),
        service::READ_MODIFY_WRITE => read_modify_write(state, &place, code, data),
        _ => Err(Status::new(Status::SERVICE_NOT_SUPPORTED)),
    });
    result.unwrap_or_else(|status| cip::reply(code, &status, &[]))
}

fn read(
    state: &State,
    place: &Place,
    code: u8,
    data: &[u8],
    fragmented: bool,
    limit: usize,
) -> Result<Vec<u8>, Status> {
    let short = || Status::new(Status::NOT_ENOUGH_DATA);
    let n = usize::from(u16_at(data, 0).ok_or_else(short)?);
    let from = if fragmented {
        u32_at(data, 2).ok_or_else(short)? as usize
    } else {
        0
    };
    let (typed, bytes) = state.read(place, n)?;
    if from > bytes.len() {
        return Err(Status::with(Status::GENERAL_ERROR, 0x2104));
    }
    let room = limit.saturating_sub(4 + typed.len());
    let end = (from + room).min(bytes.len());
    let general = if end < bytes.len() {
        Status::PARTIAL_TRANSFER
    } else {
        Status::SUCCESS
    };
    Ok(cip::reply(
        code,
        &Status::new(general),
        &[&typed[..], &bytes[from..end]].concat(),
    ))
}

fn write(
    state: &mut State,
    place: &Place,
    code: u8,
    data: &[u8],
    fragmented: bool,
) -> Result<Vec<u8>, Status> {
    let short = || Status::new(Status::NOT_ENOUGH_DATA);
    let ty = u16_at(data, 0).ok_or_else(short)?;
    let (handle, mut at) = if ty == STRUCT {
        (Some(u16_at(data, 2).ok_or_else(short)?), 4)
    } else {
        (None, 2)
    };
    let n = usize::from(u16_at(data, at).ok_or_else(short)?);
    at += 2;
    let from = if fragmented {
        at += 4;
        u32_at(data, at - 4).ok_or_else(short)? as usize
    } else {
        0
    };
    let bytes = &data[at.min(data.len())..];
    state.check_write(place, ty, handle, n)?;
    let needed = n * place.elem;
    if from + bytes.len() > needed {
        return Err(Status::new(Status::TOO_MUCH_DATA));
    }
    if !fragmented && bytes.len() < needed {
        return Err(Status::new(Status::NOT_ENOUGH_DATA));
    }
    state.put(place, from, bytes);
    Ok(cip::reply(code, &Status::default(), &[]))
}

fn read_modify_write(
    state: &mut State,
    place: &Place,
    code: u8,
    data: &[u8],
) -> Result<Vec<u8>, Status> {
    let size = usize::from(u16_at(data, 0).ok_or_else(|| Status::new(Status::NOT_ENOUGH_DATA))?);
    let masks = data
        .get(2..2 + 2 * size)
        .ok_or_else(|| Status::new(Status::NOT_ENOUGH_DATA))?;
    let (or, and) = masks.split_at(size);
    match place.ty {
        Ty::Atomic(t) if t.has_bits() && place.bit.is_none() && t.size() == Some(size) => {}
        _ => return Err(Status::with(Status::GENERAL_ERROR, Status::TYPE_MISMATCH)),
    }
    if state.tags[place.tag].read_only {
        return Err(Status::new(Status::PRIVILEGE_VIOLATION));
    }
    let bytes = &mut state.tags[place.tag].data[place.offset..place.offset + size];
    for (b, (o, a)) in bytes.iter_mut().zip(or.iter().zip(and)) {
        *b = (*b | o) & a;
    }
    Ok(cip::reply(code, &Status::default(), &[]))
}

fn multiple(state: &mut State, data: &[u8], limit: usize) -> Vec<u8> {
    let code = service::MULTIPLE_SERVICE_PACKET;
    let Ok(messages) = cip::unpack(data) else {
        return not_enough(code);
    };
    let replies: Vec<Vec<u8>> = messages
        .iter()
        .map(|m| answer(state, m, limit, false))
        .collect();
    let failed = replies.iter().any(|r| r.get(2) != Some(&0));
    let body = cip::pack(&replies);
    if 4 + body.len() > limit {
        return cip::reply(code, &Status::new(Status::REPLY_TOO_LARGE), &[]);
    }
    let general = if failed {
        Status::EMBEDDED_SERVICE_ERROR
    } else {
        Status::SUCCESS
    };
    cip::reply(code, &Status::new(general), &body)
}

/// The attribute IDs a request asks for.
fn attribute_ids(data: &[u8]) -> Option<Vec<u16>> {
    let count = usize::from(u16_at(data, 0)?);
    (0..count).map(|i| u16_at(data, 2 + 2 * i)).collect()
}

fn symbols(state: &State, segs: &[Seg], data: &[u8], limit: usize) -> Vec<u8> {
    let code = service::GET_INSTANCE_ATTRIBUTE_LIST;
    let refuse = |status: Status| cip::reply(code, &status, &[]);
    let (program, start) = match segs {
        [Seg::Class(_), Seg::Instance(n)] => (None, *n),
        [Seg::Name(p), Seg::Class(_), Seg::Instance(n)] => (Some(p.as_str()), *n),
        _ => return refuse(Status::new(Status::PATH_SEGMENT_ERROR)),
    };
    let Some(ids) = attribute_ids(data) else {
        return refuse(Status::new(Status::NOT_ENOUGH_DATA));
    };
    if ids.iter().any(|id| ![1, 2, 8].contains(id)) {
        return refuse(Status::new(ATTRIBUTE_NOT_SUPPORTED));
    }
    // Every entry in this scope, by instance.
    let mut entries: Vec<(u32, String, u16, Vec<u32>)> = Vec::new();
    let mut programs: Vec<String> = Vec::new();
    for (i, tag) in state.tags.iter().enumerate() {
        let (scope, name) = match tag.name.split_once('.') {
            Some((scope, name))
                if scope.len() > 8 && scope[..8].eq_ignore_ascii_case("program:") =>
            {
                (Some(scope), name)
            }
            _ => (None, tag.name.as_str()),
        };
        if let Some(scope) = scope {
            if !programs.iter().any(|p| p.eq_ignore_ascii_case(scope)) {
                programs.push(scope.to_string());
            }
        }
        let here = match (program, scope) {
            (None, None) => true,
            (Some(p), Some(s)) => p.eq_ignore_ascii_case(s),
            _ => false,
        };
        if here {
            let ty = State::type_word(tag.ty, tag.dims.len());
            entries.push((i as u32 + 1, name.to_string(), ty, tag.dims.clone()));
        }
    }
    match program {
        None => {
            let base = state.tags.len() as u32 + 1;
            for (k, name) in programs.iter().enumerate() {
                entries.push((base + k as u32, name.clone(), PROGRAM_TYPE, Vec::new()));
            }
        }
        Some(p) if !programs.iter().any(|q| q.eq_ignore_ascii_case(p)) => {
            return refuse(Status::new(Status::PATH_SEGMENT_ERROR));
        }
        Some(_) => {}
    }
    let mut out = Vec::new();
    let mut more = false;
    for (instance, name, ty, dims) in entries.into_iter().filter(|e| e.0 >= start) {
        let mut entry = instance.to_le_bytes().to_vec();
        for id in &ids {
            match id {
                1 => {
                    entry.extend_from_slice(&(name.len() as u16).to_le_bytes());
                    entry.extend_from_slice(name.as_bytes());
                }
                2 => entry.extend_from_slice(&ty.to_le_bytes()),
                _ => {
                    for d in 0..3 {
                        entry.extend_from_slice(&dims.get(d).copied().unwrap_or(0).to_le_bytes());
                    }
                }
            }
        }
        if 4 + out.len() + entry.len() > limit {
            more = true;
            break;
        }
        out.extend_from_slice(&entry);
    }
    let general = if more {
        Status::PARTIAL_TRANSFER
    } else {
        Status::SUCCESS
    };
    cip::reply(code, &Status::new(general), &out)
}

/// A template's definition: each member's info, type and offset, then
/// the names.
fn definition(state: &State, id: u16) -> Option<Vec<u8>> {
    let layout = state.layout(id)?;
    let mut out = Vec::new();
    for f in &layout.fields {
        let info = f.bit.map_or(f.len as u16, u16::from);
        out.extend_from_slice(&info.to_le_bytes());
        out.extend_from_slice(&State::type_word(f.ty, usize::from(f.len > 0)).to_le_bytes());
        out.extend_from_slice(&f.offset.to_le_bytes());
    }
    out.extend_from_slice(layout.name.as_bytes());
    out.extend_from_slice(b";n\0");
    for f in &layout.fields {
        out.extend_from_slice(f.name.as_bytes());
        out.push(0);
    }
    Some(out)
}

fn template_attributes(state: &State, id: u32, data: &[u8]) -> Vec<u8> {
    let code = service::GET_ATTRIBUTE_LIST;
    let (Some(layout), Some(def)) = (
        u16::try_from(id).ok().and_then(|id| state.layout(id)),
        u16::try_from(id).ok().and_then(|id| definition(state, id)),
    ) else {
        return cip::reply(code, &Status::new(Status::PATH_DESTINATION_UNKNOWN), &[]);
    };
    let Some(ids) = attribute_ids(data) else {
        return not_enough(code);
    };
    let mut out = (ids.len() as u16).to_le_bytes().to_vec();
    for attr in ids {
        out.extend_from_slice(&attr.to_le_bytes());
        match attr {
            1 => out.extend_from_slice(&[0, 0, layout.handle as u8, (layout.handle >> 8) as u8]),
            2 => {
                out.extend_from_slice(&[0, 0]);
                out.extend_from_slice(&(layout.fields.len() as u16).to_le_bytes());
            }
            4 => {
                out.extend_from_slice(&[0, 0]);
                out.extend_from_slice(&((def.len() as u32 + 23).div_ceil(4)).to_le_bytes());
            }
            5 => {
                out.extend_from_slice(&[0, 0]);
                out.extend_from_slice(&layout.size.to_le_bytes());
            }
            _ => out.extend_from_slice(&u16::from(ATTRIBUTE_NOT_SUPPORTED).to_le_bytes()),
        }
    }
    cip::reply(code, &Status::default(), &out)
}

fn template_read(state: &State, id: u32, data: &[u8], limit: usize) -> Vec<u8> {
    let code = service::READ_TAG;
    let Some(def) = u16::try_from(id).ok().and_then(|id| definition(state, id)) else {
        return cip::reply(code, &Status::new(Status::PATH_DESTINATION_UNKNOWN), &[]);
    };
    let (Some(from), Some(ask)) = (u32_at(data, 0), u16_at(data, 4)) else {
        return not_enough(code);
    };
    let from = from as usize;
    if from > def.len() {
        return cip::reply(code, &Status::with(Status::GENERAL_ERROR, 0x2104), &[]);
    }
    let wanted = (from + usize::from(ask)).min(def.len());
    let end = wanted.min(from + limit.saturating_sub(4));
    let general = if end < wanted {
        Status::PARTIAL_TRANSFER
    } else {
        Status::SUCCESS
    };
    cip::reply(code, &Status::new(general), &def[from..end])
}

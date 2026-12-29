//! Asking a TwinCAT PLC where its symbols are, and reading many places in
//! one request. These run on a [`Link`](super::link::Link)'s thread.

use ads::client::{ReadRequest, WriteReadRequest};
use ads::Device;

/// Index groups of TwinCAT's symbol services.
pub(super) mod group {
    /// A symbol's location and size by name.
    pub const SYMINFO_BYNAME: u32 = 0xF007;
    /// The symbol table's version, which a download or online change moves.
    pub const SYMVERSION: u32 = 0xF008;
    /// A symbol's location, size and type by name.
    pub const SYMINFO_BYNAME_EX: u32 = 0xF009;
}

/// The most requests TwinCAT takes in one sum command.
pub(super) const SUM_MOST: usize = 500;

/// The most bytes one sum read asks for.
const SUM_BYTES: usize = 60_000;

/// What a PLC said of a symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Info {
    pub group: u32,
    pub offset: u32,
    pub size: usize,
    /// Its ADS base type (ADST_*); 0 when the PLC said only where it is.
    pub base_type: u32,
    /// Its type's name, as `REAL` or `STRING(80)`; empty when unsaid.
    pub type_name: String,
}

/// Why one request of many failed, as the PLC said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refused {
    pub code: u32,
    pub why: String,
}

impl Refused {
    fn of(e: ads::Error) -> Refused {
        let code = match e {
            ads::Error::Ads(_, _, code) => code,
            _ => 0,
        };
        Refused {
            code,
            why: said(code).map_or_else(|| e.to_string(), str::to_string),
        }
    }
}

/// The PLC's refusals said plainly, for those a point meets.
pub(super) fn said(code: u32) -> Option<&'static str> {
    Some(match code {
        0x710 => "no such symbol on the PLC",
        0x711 => "the PLC's program changed: looking again",
        0x704 => "the PLC does not permit reading or writing it",
        0x705 => "the PLC says the size is not the symbol's",
        0x702 | 0x703 => "the PLC has nothing at that location",
        _ => return None,
    })
}

/// A service the PLC does not have: an older runtime says 0x702, no such
/// index group, where a newer says 0x701.
fn unserved(e: &ads::Error) -> bool {
    matches!(code(e), Some(0x701 | 0x702))
}

pub(super) fn code(e: &ads::Error) -> Option<u32> {
    match e {
        ads::Error::Ads(_, _, code) => Some(*code),
        _ => None,
    }
}

/// An AdsSymbolEntry, as SYMINFO_BYNAME_EX gives it.
pub(super) fn decode_entry(data: &[u8]) -> Result<Info, String> {
    let short = || "the PLC's symbol information is cut short".to_string();
    let word = |at: usize| -> Result<u32, String> {
        data.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(short)
    };
    let half = |at: usize| -> Result<usize, String> {
        data.get(at..at + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
            .ok_or_else(short)
    };
    let (group, offset, size, base_type) = (word(4)?, word(8)?, word(12)?, word(16)?);
    let (name_len, type_len) = (half(24)?, half(26)?);
    let type_at = 30 + name_len + 1;
    let type_name = data.get(type_at..type_at + type_len).ok_or_else(short)?;
    Ok(Info {
        group,
        offset,
        size: size as usize,
        base_type,
        type_name: String::from_utf8_lossy(type_name).into_owned(),
    })
}

/// Look up `names`: each one's information, or why the PLC refused it.
/// In sum requests where the PLC takes them, one at a time where not, and
/// by location alone where it does not say types.
pub(super) fn look_up(
    device: Device<'_>,
    names: &[String],
) -> ads::Result<Vec<Result<Info, Refused>>> {
    let mut out = Vec::with_capacity(names.len());
    for chunk in names.chunks(SUM_MOST) {
        match look_up_sum(device, chunk) {
            Ok(found) => out.extend(found),
            Err(e) if unserved(&e) => {
                for name in chunk {
                    out.push(look_up_one(device, name)?);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn look_up_sum(device: Device<'_>, names: &[String]) -> ads::Result<Vec<Result<Info, Refused>>> {
    let mut buffers = vec![vec![0u8; 1024]; names.len()];
    let mut requests: Vec<WriteReadRequest<'_>> = names
        .iter()
        .zip(buffers.iter_mut())
        .map(|(name, buffer)| {
            WriteReadRequest::new(group::SYMINFO_BYNAME_EX, 0, name.as_bytes(), buffer)
        })
        .collect();
    device.write_read_multi(&mut requests)?;
    let firsts: Vec<_> = requests
        .iter()
        .map(|r| r.data().map(decode_entry))
        .collect();
    drop(requests);
    let mut out = Vec::with_capacity(names.len());
    for (name, first) in names.iter().zip(firsts) {
        out.push(match first {
            Ok(Ok(info)) => Ok(info),
            Ok(Err(why)) => Err(Refused { code: 0, why }),
            // Too long for its buffer, or not a service of this PLC.
            Err(e) if code(&e) == Some(0x705) || unserved(&e) => look_up_one(device, name)?,
            Err(e) => Err(Refused::of(e)),
        });
    }
    Ok(out)
}

fn look_up_one(device: Device<'_>, name: &str) -> ads::Result<Result<Info, Refused>> {
    let mut buffer = vec![0u8; 1 << 16];
    match device.write_read(group::SYMINFO_BYNAME_EX, 0, name.as_bytes(), &mut buffer) {
        Ok(n) => Ok(
            decode_entry(&buffer[..n.min(buffer.len())]).map_err(|why| Refused { code: 0, why })
        ),
        // A PLC that says where a symbol is, not its type.
        Err(e) if unserved(&e) => {
            let mut place = [0u8; 12];
            Ok(
                match device.write_read_exact(group::SYMINFO_BYNAME, 0, name.as_bytes(), &mut place)
                {
                    Ok(()) => {
                        let word = |at: usize| {
                            u32::from_le_bytes([
                                place[at],
                                place[at + 1],
                                place[at + 2],
                                place[at + 3],
                            ])
                        };
                        Ok(Info {
                            group: word(0),
                            offset: word(4),
                            size: word(8) as usize,
                            base_type: 0,
                            type_name: String::new(),
                        })
                    }
                    Err(e) if code(&e).is_some() => Err(Refused::of(e)),
                    Err(e) => return Err(e),
                },
            )
        }
        Err(e) if code(&e).is_some() => Ok(Err(Refused::of(e))),
        Err(e) => Err(e),
    }
}

/// The symbol table's version, as one place to read.
pub(super) const VERSION: (u32, u32, usize) = (group::SYMVERSION, 0, 1);

/// Read each `(group, offset, size)`: its bytes, or why not. In sum reads
/// while `sum` (cleared when the PLC takes none), one at a time otherwise.
pub(super) fn read_many(
    device: Device<'_>,
    places: &[(u32, u32, usize)],
    sum: &mut bool,
) -> ads::Result<Vec<Result<Vec<u8>, Refused>>> {
    let mut out = Vec::with_capacity(places.len());
    let mut rest = places;
    while !rest.is_empty() {
        // As many as fit one request, and at least one.
        let mut take = 0;
        let mut bytes = 0;
        while take < rest.len()
            && take < SUM_MOST
            && (take == 0 || bytes + rest[take].2 <= SUM_BYTES)
        {
            bytes += rest[take].2;
            take += 1;
        }
        let (chunk, after) = rest.split_at(take);
        rest = after;
        if *sum {
            match read_sum(device, chunk) {
                Ok(found) => {
                    out.extend(found);
                    continue;
                }
                Err(e) if unserved(&e) => *sum = false,
                Err(e) => return Err(e),
            }
        }
        for &(group, offset, size) in chunk {
            let mut buffer = vec![0u8; size];
            out.push(match device.read(group, offset, &mut buffer) {
                Ok(n) => {
                    buffer.truncate(n);
                    Ok(buffer)
                }
                Err(e) if code(&e).is_some() => Err(Refused::of(e)),
                Err(e) => return Err(e),
            });
        }
    }
    Ok(out)
}

fn read_sum(
    device: Device<'_>,
    places: &[(u32, u32, usize)],
) -> ads::Result<Vec<Result<Vec<u8>, Refused>>> {
    let mut buffers: Vec<Vec<u8>> = places.iter().map(|p| vec![0u8; p.2]).collect();
    let mut requests: Vec<ReadRequest<'_>> = places
        .iter()
        .zip(buffers.iter_mut())
        .map(|(&(group, offset, _), buffer)| ReadRequest::new(group, offset, buffer))
        .collect();
    device.read_multi(&mut requests)?;
    Ok(requests
        .iter()
        .map(|r| r.data().map(<[u8]>::to_vec).map_err(Refused::of))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AdsSymbolEntry as TwinCAT lays it out.
    fn entry(group: u32, offset: u32, size: u32, base: u32, name: &str, ty: &str) -> Vec<u8> {
        let mut e = Vec::new();
        e.extend(0u32.to_le_bytes());
        for n in [group, offset, size, base, 0] {
            e.extend(n.to_le_bytes());
        }
        for n in [name.len(), ty.len(), 0] {
            e.extend((n as u16).to_le_bytes());
        }
        for s in [name, ty, ""] {
            e.extend(s.as_bytes());
            e.push(0);
        }
        let n = e.len() as u32;
        e[..4].copy_from_slice(&n.to_le_bytes());
        e
    }

    #[test]
    fn an_entry_says_where_and_what() {
        let e = entry(0x4040, 16, 81, 30, "MAIN.sName", "STRING(80)");
        assert_eq!(
            decode_entry(&e),
            Ok(Info {
                group: 0x4040,
                offset: 16,
                size: 81,
                base_type: 30,
                type_name: "STRING(80)".into()
            })
        );
        // Cut anywhere, it says so rather than failing.
        for cut in 0..e.len() - 4 {
            if let Err(why) = decode_entry(&e[..cut]) {
                assert!(why.contains("cut short"), "{cut}: {why}");
            }
        }
        assert!(decode_entry(&e[..20]).is_err());
    }

    #[test]
    fn refusals_a_point_meets_are_said_plainly() {
        assert_eq!(said(0x710), Some("no such symbol on the PLC"));
        assert_eq!(said(0x1234), None);
    }
}

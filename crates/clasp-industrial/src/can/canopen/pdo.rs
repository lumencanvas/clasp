//! Transmit PDOs (CiA 301 section 7.2.2): the process data a node sends
//! by itself, each frame its mapped objects packed one after another,
//! least significant bit first. The gateway reads a node's mappings with
//! SDO (communication 0x1800 to 0x1803, mapping 0x1A00 to 0x1A03), then
//! takes each mapped object's value from the frames.

/// The first TPDO communication parameter object.
pub const COMMUNICATION: u16 = 0x1800;
/// The first TPDO mapping object.
pub const MAPPING: u16 = 0x1A00;

/// One object a PDO carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapped {
    pub index: u16,
    pub sub: u8,
    /// Where in the frame it starts, in bits.
    pub offset: u16,
    pub bits: u8,
}

/// A TPDO: the frame identifier it is sent with, and what it carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tpdo {
    pub cob: u32,
    pub objects: Vec<Mapped>,
}

impl Tpdo {
    /// The TPDO a communication parameter's COB-ID and mapping entries
    /// make, if it is in use: bit 31 of the COB-ID marks one that is not,
    /// and a 29-bit one is left out (the predefined set is 11 bits).
    pub fn from_parameters(cob_id: u32, entries: &[u32]) -> Option<Tpdo> {
        if cob_id & 0x8000_0000 != 0 || cob_id & 0x2000_0000 != 0 || entries.is_empty() {
            return None;
        }
        let mut offset = 0u16;
        let mut objects = Vec::new();
        for &entry in entries {
            let index = (entry >> 16) as u16;
            let sub = (entry >> 8) as u8;
            let bits = entry as u8;
            if bits == 0 {
                return None;
            }
            // Indexes 1 to 7 are dummy entries: bits to pass over.
            if index > 7 {
                objects.push(Mapped {
                    index,
                    sub,
                    offset,
                    bits,
                });
            }
            offset += u16::from(bits);
        }
        (offset <= 64).then_some(Tpdo {
            cob: cob_id & 0x7FF,
            objects,
        })
    }
}

/// The bytes of `mapped` in a frame's `data`, least significant first,
/// or none if the frame is too short.
pub fn take(data: &[u8], mapped: &Mapped) -> Option<Vec<u8>> {
    let end = usize::from(mapped.offset) + usize::from(mapped.bits);
    if end > data.len() * 8 {
        return None;
    }
    let mut word = [0u8; 8];
    word[..data.len().min(8)].copy_from_slice(&data[..data.len().min(8)]);
    let all = u64::from_le_bytes(word);
    let bits = u32::from(mapped.bits);
    let value = if bits >= 64 {
        all
    } else {
        (all >> mapped.offset) & ((1u64 << bits) - 1)
    };
    Some(value.to_le_bytes()[..usize::from(mapped.bits).div_ceil(8)].to_vec())
}

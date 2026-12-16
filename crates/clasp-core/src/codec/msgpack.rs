//! Decoding of v2 MessagePack frames, kept for backward compatibility.

use super::value::MAX_DECODE_DEPTH;
use super::*;

pub(super) fn is_msgpack_map(byte: u8) -> bool {
    // fixmap: 0x80-0x8F, map16: 0xDE, map32: 0xDF
    (byte & 0xF0) == 0x80 || byte == 0xDE || byte == 0xDF
}

pub(super) fn decode_v2_msgpack(bytes: &[u8]) -> Result<Message> {
    // rmp-serde deserializes self-describing msgpack recursively with no depth
    // limit, so a deeply nested array/map chain (a few bytes per level) would
    // recurse the stack to exhaustion and abort the process. Bound the nesting
    // iteratively before handing the bytes to the recursive deserializer.
    if msgpack_exceeds_depth(bytes, MAX_DECODE_DEPTH) {
        return Err(Error::DecodeError("msgpack nesting too deep".to_string()));
    }
    rmp_serde::from_slice(bytes).map_err(|e| Error::DecodeError(e.to_string()))
}

/// Iteratively walk a msgpack byte stream and report whether container nesting
/// exceeds `max`. This never recurses, so it is safe on hostile input; it only
/// needs to UPPER-BOUND the nesting (a truncated or malformed stream just stops
/// the walk and lets the real deserializer return the error).
pub(super) fn msgpack_exceeds_depth(bytes: &[u8], max: usize) -> bool {
    // Read a big-endian length of `n` bytes at `i`, advancing `i`; 0 if short.
    fn read_len(bytes: &[u8], i: &mut usize, n: usize) -> u64 {
        if *i + n > bytes.len() {
            *i = bytes.len();
            return 0;
        }
        let mut v: u64 = 0;
        for _ in 0..n {
            v = (v << 8) | bytes[*i] as u64;
            *i += 1;
        }
        v
    }

    // `stack` holds the count of child VALUES still to be read at each open
    // container level; its length is the current nesting depth.
    let mut stack: Vec<u64> = vec![1]; // one root value to read
    let mut i = 0usize;
    while let Some(top) = stack.last_mut() {
        if *top == 0 {
            stack.pop();
            continue;
        }
        *top -= 1;
        if i >= bytes.len() {
            return false; // truncated; the deserializer will report it
        }
        let marker = bytes[i];
        i += 1;
        // (bytes to skip after the marker, child values opened) per marker.
        let (skip, children): (u64, u64) = match marker {
            0x00..=0x7f | 0xe0..=0xff => (0, 0), // fixint (pos/neg)
            0xc0..=0xc3 => (0, 0),               // nil, (unused), false, true
            0x80..=0x8f => (0, 2 * (marker & 0x0f) as u64), // fixmap
            0x90..=0x9f => (0, (marker & 0x0f) as u64), // fixarray
            0xa0..=0xbf => ((marker & 0x1f) as u64, 0), // fixstr
            0xcc | 0xd0 => (1, 0),               // uint8 / int8
            0xcd | 0xd1 => (2, 0),               // uint16 / int16
            0xce | 0xd2 | 0xca => (4, 0),        // uint32 / int32 / f32
            0xcf | 0xd3 | 0xcb => (8, 0),        // uint64 / int64 / f64
            0xd4 => (2, 0),                      // fixext1 (type+1)
            0xd5 => (3, 0),                      // fixext2
            0xd6 => (5, 0),                      // fixext4
            0xd7 => (9, 0),                      // fixext8
            0xd8 => (17, 0),                     // fixext16
            0xc4 | 0xd9 => {
                let n = read_len(bytes, &mut i, 1);
                (n, 0)
            } // bin8 / str8
            0xc5 | 0xda => {
                let n = read_len(bytes, &mut i, 2);
                (n, 0)
            } // bin16 / str16
            0xc6 | 0xdb => {
                let n = read_len(bytes, &mut i, 4);
                (n, 0)
            } // bin32 / str32
            0xc7 => {
                let n = read_len(bytes, &mut i, 1);
                (n + 1, 0)
            } // ext8 (len+type)
            0xc8 => {
                let n = read_len(bytes, &mut i, 2);
                (n + 1, 0)
            } // ext16
            0xc9 => {
                let n = read_len(bytes, &mut i, 4);
                (n + 1, 0)
            } // ext32
            0xdc => {
                let n = read_len(bytes, &mut i, 2);
                (0, n)
            } // array16
            0xdd => {
                let n = read_len(bytes, &mut i, 4);
                (0, n)
            } // array32
            0xde => {
                let n = read_len(bytes, &mut i, 2);
                (0, 2 * n)
            } // map16
            0xdf => {
                let n = read_len(bytes, &mut i, 4);
                (0, 2 * n)
            } // map32
        };
        i = i.saturating_add(skip as usize);
        if children > 0 {
            stack.push(children);
            if stack.len() > max {
                return true;
            }
        }
    }
    false
}

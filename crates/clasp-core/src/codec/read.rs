//! Bounds-checked reads for the binary decoder.

use super::*;

// Bounds-checked scalar reads for the v3 binary decoder.
//
// `bytes::Buf::get_*` PANICS on buffer underflow. The frame layer validates the
// outer payload length, but a frame's payload can still be internally short (a
// flag claims a field that is not present), so a malformed or truncated frame
// must decode to an `Err`, never panic. With the workspace built `panic =
// "abort"`, an unchecked read on hostile bytes would abort the whole process;
// these helpers return `BufferTooSmall` instead. See the `decode_*` functions.
macro_rules! try_get {
    ($name:ident, $ty:ty, $get:ident, $width:expr) => {
        #[inline]
        pub(super) fn $name(buf: &mut &[u8]) -> Result<$ty> {
            if buf.remaining() < $width {
                return Err(Error::BufferTooSmall {
                    needed: $width,
                    have: buf.remaining(),
                });
            }
            Ok(buf.$get())
        }
    };
}

try_get!(try_get_u8, u8, get_u8, 1);
try_get!(try_get_u16, u16, get_u16, 2);
try_get!(try_get_u32, u32, get_u32, 4);
try_get!(try_get_u64, u64, get_u64, 8);
try_get!(try_get_i8, i8, get_i8, 1);
try_get!(try_get_i16, i16, get_i16, 2);
try_get!(try_get_i32, i32, get_i32, 4);
try_get!(try_get_i64, i64, get_i64, 8);
try_get!(try_get_f32, f32, get_f32, 4);
try_get!(try_get_f64, f64, get_f64, 8);

#[inline(always)]
pub(super) fn decode_string(buf: &mut &[u8]) -> Result<String> {
    if buf.remaining() < 2 {
        return Err(Error::BufferTooSmall {
            needed: 2,
            have: buf.remaining(),
        });
    }
    let len = try_get_u16(buf)? as usize;
    if buf.remaining() < len {
        return Err(Error::BufferTooSmall {
            needed: len,
            have: buf.remaining(),
        });
    }
    let bytes = &buf[..len];
    buf.advance(len);
    String::from_utf8(bytes.to_vec()).map_err(|e| Error::DecodeError(e.to_string()))
}

/// The optional `[flags:u8]` and, if bit 0, `[correlation_id:u32]` that
/// end a GET or SNAPSHOT. A 4.5 encoder writes neither, and a 4.5 decoder
/// ignores both.
pub(super) fn decode_correlation(buf: &mut &[u8]) -> Result<Option<u32>> {
    if !buf.has_remaining() {
        return Ok(None);
    }
    let flags = try_get_u8(buf)?;
    if flags & 0x01 != 0 {
        Ok(Some(try_get_u32(buf)?))
    } else {
        Ok(None)
    }
}

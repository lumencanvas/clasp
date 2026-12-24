//! Values and the type, signal and phase codes, both ways.

use super::read::*;
use super::*;

#[inline(always)]
pub(super) fn encode_string(buf: &mut BytesMut, s: &str) -> Result<()> {
    let bytes = s.as_bytes();
    if bytes.len() > u16::MAX as usize {
        return Err(Error::PayloadTooLarge(bytes.len()));
    }
    buf.put_u16(bytes.len() as u16);
    buf.extend_from_slice(bytes);
    Ok(())
}

#[inline]
pub(super) fn encode_value_data(buf: &mut BytesMut, value: &Value) -> Result<()> {
    match value {
        Value::Null => {} // Type code is enough
        Value::Bool(b) => buf.put_u8(if *b { 1 } else { 0 }),
        Value::Int(i) => buf.put_i64(*i),
        Value::Float(f) => buf.put_f64(*f),
        Value::String(s) => encode_string(buf, s)?,
        Value::Bytes(b) => {
            buf.put_u16(b.len() as u16);
            buf.extend_from_slice(b);
        }
        Value::Array(arr) => {
            buf.put_u16(arr.len() as u16);
            for item in arr {
                buf.put_u8(value_type_code(item));
                encode_value_data(buf, item)?;
            }
        }
        Value::Map(map) => {
            buf.put_u16(map.len() as u16);
            for (key, val) in map {
                encode_string(buf, key)?;
                buf.put_u8(value_type_code(val));
                encode_value_data(buf, val)?;
            }
        }
    }
    Ok(())
}

#[inline(always)]
pub(super) fn value_type_code(value: &Value) -> u8 {
    match value {
        Value::Null => val::NULL,
        Value::Bool(_) => val::BOOL,
        Value::Int(_) => val::I64,
        Value::Float(_) => val::F64,
        Value::String(_) => val::STRING,
        Value::Bytes(_) => val::BYTES,
        Value::Array(_) => val::ARRAY,
        Value::Map(_) => val::MAP,
    }
}

pub(super) fn signal_type_code(sig: SignalType) -> u8 {
    match sig {
        SignalType::Param => sig::PARAM,
        SignalType::Event => sig::EVENT,
        SignalType::Stream => sig::STREAM,
        SignalType::Gesture => sig::GESTURE,
        SignalType::Timeline => sig::TIMELINE,
    }
}

pub(super) fn gesture_phase_code(phase: GesturePhase) -> u8 {
    match phase {
        GesturePhase::Start => phase::START,
        GesturePhase::Move => phase::MOVE,
        GesturePhase::End => phase::END,
        GesturePhase::Cancel => phase::CANCEL,
    }
}

/// Maximum container/message nesting the binary decoder will descend before
/// returning an error, so a deeply nested hostile frame cannot recurse the
/// stack to exhaustion (which aborts under panic = "abort"). 32 is far above any
/// real message and well under the stack budget.
pub(super) const MAX_DECODE_DEPTH: usize = 32;

#[inline]
pub(super) fn decode_value_data(buf: &mut &[u8], vtype: u8) -> Result<Value> {
    decode_value_at_depth(buf, vtype, 0)
}

pub(super) fn decode_value_at_depth(buf: &mut &[u8], vtype: u8, depth: usize) -> Result<Value> {
    if depth > MAX_DECODE_DEPTH {
        return Err(Error::DecodeError("value nesting too deep".to_string()));
    }
    match vtype {
        val::NULL => Ok(Value::Null),
        val::BOOL => {
            let b = try_get_u8(buf)?;
            Ok(Value::Bool(b != 0))
        }
        val::I8 => {
            let i = try_get_i8(buf)? as i64;
            Ok(Value::Int(i))
        }
        val::I16 => {
            let i = try_get_i16(buf)? as i64;
            Ok(Value::Int(i))
        }
        val::I32 => {
            let i = try_get_i32(buf)? as i64;
            Ok(Value::Int(i))
        }
        val::I64 => {
            let i = try_get_i64(buf)?;
            Ok(Value::Int(i))
        }
        val::F32 => {
            let f = try_get_f32(buf)? as f64;
            Ok(Value::Float(f))
        }
        val::F64 => {
            let f = try_get_f64(buf)?;
            Ok(Value::Float(f))
        }
        val::STRING => {
            let s = decode_string(buf)?;
            Ok(Value::String(s))
        }
        val::BYTES => {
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
            let bytes = buf[..len].to_vec();
            buf.advance(len);
            Ok(Value::Bytes(bytes))
        }
        val::ARRAY => {
            let count = try_get_u16(buf)? as usize;
            // Values nest, so a reservation per level would add up across
            // levels; grow as elements actually arrive instead.
            let mut arr = Vec::new();
            for _ in 0..count {
                let item_type = try_get_u8(buf)?;
                arr.push(decode_value_at_depth(buf, item_type, depth + 1)?);
            }
            Ok(Value::Array(arr))
        }
        val::MAP => {
            let count = try_get_u16(buf)? as usize;
            let mut map = HashMap::new();
            for _ in 0..count {
                let key = decode_string(buf)?;
                let val_type = try_get_u8(buf)?;
                let val = decode_value_at_depth(buf, val_type, depth + 1)?;
                map.insert(key, val);
            }
            Ok(Value::Map(map))
        }
        _ => Err(Error::DecodeError(format!(
            "unknown value type: 0x{:02x}",
            vtype
        ))),
    }
}

pub(super) fn signal_type_from_code(code: u8) -> SignalType {
    match code {
        sig::PARAM => SignalType::Param,
        sig::EVENT => SignalType::Event,
        sig::STREAM => SignalType::Stream,
        sig::GESTURE => SignalType::Gesture,
        sig::TIMELINE => SignalType::Timeline,
        _ => SignalType::Event, // Default
    }
}

pub(super) fn gesture_phase_from_code(code: u8) -> GesturePhase {
    match code {
        phase::START => GesturePhase::Start,
        phase::MOVE => GesturePhase::Move,
        phase::END => GesturePhase::End,
        phase::CANCEL => GesturePhase::Cancel,
        _ => GesturePhase::Start, // Default
    }
}

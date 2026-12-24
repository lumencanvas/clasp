//! Binary decoding of each message type. Every read is bounds-checked: a
//! short or hostile frame decodes to an error, never a panic.

use super::read::*;
use super::value::*;
use super::*;

/// Capacity to reserve for `count` elements still to be read from `buf`,
/// each at least `min_size` bytes on the wire. The count comes off the wire,
/// so it says how many elements a frame claims, not how many it holds:
/// reserving it outright would let a frame of a few bytes set aside megabytes.
pub(super) fn claimed(count: usize, buf: &[u8], min_size: usize) -> usize {
    count.min(buf.len() / min_size.max(1))
}

pub(super) fn decode_v3_binary(bytes: &[u8]) -> Result<Message> {
    decode_v3_binary_at_depth(bytes, 0)
}

pub(super) fn decode_v3_binary_at_depth(bytes: &[u8], depth: usize) -> Result<Message> {
    if depth > MAX_DECODE_DEPTH {
        return Err(Error::DecodeError("message nesting too deep".to_string()));
    }
    if bytes.is_empty() {
        return Err(Error::BufferTooSmall { needed: 1, have: 0 });
    }

    let mut buf = bytes;
    let msg_type = try_get_u8(&mut buf)?;

    match msg_type {
        msg::HELLO => decode_hello(&mut buf),
        msg::WELCOME => decode_welcome(&mut buf),
        msg::ANNOUNCE => decode_announce(&mut buf),
        msg::SUBSCRIBE => decode_subscribe(&mut buf),
        msg::UNSUBSCRIBE => decode_unsubscribe(&mut buf),
        msg::PUBLISH => decode_publish(&mut buf),
        msg::SET => decode_set(&mut buf),
        msg::GET => decode_get(&mut buf),
        msg::SNAPSHOT => decode_snapshot(&mut buf),
        msg::REPLAY => decode_replay(&mut buf),
        msg::LOGGED => decode_logged(&mut buf),
        msg::FEDERATION_SYNC => decode_federation_sync(&mut buf),
        msg::BUNDLE => decode_bundle(&mut buf, depth),
        msg::SYNC => decode_sync(&mut buf),
        msg::PING => Ok(Message::Ping),
        msg::PONG => Ok(Message::Pong),
        msg::ACK => decode_ack(&mut buf),
        msg::ERROR => decode_error(&mut buf),
        msg::QUERY => decode_query(&mut buf),
        msg::RESULT => decode_result(&mut buf),
        _ => Err(Error::UnknownMessageType(msg_type)),
    }
}

#[inline]
pub(super) fn decode_set(buf: &mut &[u8]) -> Result<Message> {
    let flags = try_get_u8(buf)?;
    let vtype = flags & 0x0F;
    let has_rev = (flags & 0x80) != 0;
    let lock = (flags & 0x40) != 0;
    let unlock = (flags & 0x20) != 0;
    let has_ttl = (flags & 0x10) != 0;

    let address = decode_string(buf)?;
    let value = decode_value_data(buf, vtype)?;

    let revision = if has_rev {
        Some(try_get_u64(buf)?)
    } else {
        None
    };

    let ttl = if has_ttl {
        let raw = try_get_u32(buf)?;
        if raw == 0 {
            Some(Ttl::Never)
        } else if raw & 0x8000_0000 != 0 {
            Some(Ttl::Absolute(raw & 0x7FFF_FFFF))
        } else {
            Some(Ttl::Sliding(raw))
        }
    } else {
        None
    };

    Ok(Message::Set(SetMessage {
        address,
        value,
        revision,
        lock,
        unlock,
        ttl,
    }))
}

pub(super) fn decode_publish(buf: &mut &[u8]) -> Result<Message> {
    let flags = try_get_u8(buf)?;
    let sig_code = (flags >> 5) & 0x07;
    let has_ts = (flags & 0x10) != 0;
    let has_id = (flags & 0x08) != 0;
    let phase_code = flags & 0x07;

    let address = decode_string(buf)?;

    // Value indicator
    let value_indicator = try_get_u8(buf)?;
    let (value, payload, samples) = match value_indicator {
        0 => (None, None, None),
        1 => {
            let vtype = try_get_u8(buf)?;
            let v = decode_value_data(buf, vtype)?;
            (Some(v), None, None)
        }
        2 => {
            let count = try_get_u16(buf)? as usize;
            let mut s = Vec::with_capacity(claimed(count, buf, 8));
            for _ in 0..count {
                s.push(try_get_f64(buf)?);
            }
            (None, None, Some(s))
        }
        _ => (None, None, None),
    };

    let timestamp = if has_ts {
        Some(try_get_u64(buf)?)
    } else {
        None
    };
    let id = if has_id {
        Some(try_get_u32(buf)?)
    } else {
        None
    };

    // Rate (if remaining bytes)
    let rate = if buf.remaining() >= 4 {
        Some(try_get_u32(buf)?)
    } else {
        None
    };

    let signal = Some(signal_type_from_code(sig_code));
    let phase = Some(gesture_phase_from_code(phase_code));
    // A timeline travels as the value; it stays there for code that reads
    // the value, as clients' callbacks do.
    let timeline = match signal {
        Some(SignalType::Timeline) => value.as_ref().and_then(TimelineData::from_value),
        _ => None,
    };

    Ok(Message::Publish(PublishMessage {
        address,
        signal,
        value,
        payload,
        samples,
        rate,
        id,
        phase,
        timestamp,
        timeline,
    }))
}

pub(super) fn decode_hello(buf: &mut &[u8]) -> Result<Message> {
    let version = try_get_u8(buf)?;
    let feature_flags = try_get_u8(buf)?;

    let mut features = Vec::new();
    if feature_flags & 0x80 != 0 {
        features.push("param".to_string());
    }
    if feature_flags & 0x40 != 0 {
        features.push("event".to_string());
    }
    if feature_flags & 0x20 != 0 {
        features.push("stream".to_string());
    }
    if feature_flags & 0x10 != 0 {
        features.push("gesture".to_string());
    }
    if feature_flags & 0x08 != 0 {
        features.push("timeline".to_string());
    }
    if feature_flags & 0x04 != 0 {
        features.push("federation".to_string());
    }
    if feature_flags & 0x02 != 0 {
        features.push("noack".to_string());
    }
    if feature_flags & 0x01 != 0 {
        features.push("notfound".to_string());
    }

    let name = decode_string(buf)?;
    let token_str = decode_string(buf)?;
    let token = if token_str.is_empty() {
        None
    } else {
        Some(token_str)
    };

    Ok(Message::Hello(HelloMessage {
        version,
        name,
        features,
        capabilities: None,
        token,
    }))
}

pub(super) fn decode_welcome(buf: &mut &[u8]) -> Result<Message> {
    let version = try_get_u8(buf)?;
    let feature_flags = try_get_u8(buf)?;

    let mut features = Vec::new();
    if feature_flags & 0x80 != 0 {
        features.push("param".to_string());
    }
    if feature_flags & 0x40 != 0 {
        features.push("event".to_string());
    }
    if feature_flags & 0x20 != 0 {
        features.push("stream".to_string());
    }
    if feature_flags & 0x10 != 0 {
        features.push("gesture".to_string());
    }
    if feature_flags & 0x08 != 0 {
        features.push("timeline".to_string());
    }
    if feature_flags & 0x02 != 0 {
        features.push("resume".to_string());
    }
    if feature_flags & 0x01 != 0 {
        features.push("getid".to_string());
    }

    let time = try_get_u64(buf)?;
    let session = decode_string(buf)?;
    let name = decode_string(buf)?;

    let token_str = decode_string(buf)?;
    let token = if token_str.is_empty() {
        None
    } else {
        Some(token_str)
    };

    Ok(Message::Welcome(WelcomeMessage {
        version,
        session,
        name,
        features,
        time,
        token,
    }))
}

pub(super) fn decode_announce(buf: &mut &[u8]) -> Result<Message> {
    let namespace = decode_string(buf)?;
    let count = try_get_u16(buf)? as usize;

    let mut signals = Vec::with_capacity(claimed(count, buf, 3));
    for _ in 0..count {
        let address = decode_string(buf)?;
        let sig_code = try_get_u8(buf)?;
        let opt_flags = try_get_u8(buf)?;

        let datatype = if opt_flags & 0x01 != 0 {
            Some(decode_string(buf)?)
        } else {
            None
        };
        let access = if opt_flags & 0x02 != 0 {
            Some(decode_string(buf)?)
        } else {
            None
        };

        let meta = if opt_flags & 0x04 != 0 {
            let meta_flags = try_get_u8(buf)?;

            let unit = if meta_flags & 0x01 != 0 {
                Some(decode_string(buf)?)
            } else {
                None
            };
            let range = if meta_flags & 0x02 != 0 {
                let min = try_get_f64(buf)?;
                let max = try_get_f64(buf)?;
                Some((min, max))
            } else {
                None
            };
            let default = if meta_flags & 0x04 != 0 {
                let vtype = try_get_u8(buf)?;
                Some(decode_value_data(buf, vtype)?)
            } else {
                None
            };
            let description = if meta_flags & 0x08 != 0 {
                Some(decode_string(buf)?)
            } else {
                None
            };

            Some(SignalMeta {
                unit,
                range,
                default,
                description,
            })
        } else {
            None
        };

        signals.push(SignalDefinition {
            address,
            signal_type: signal_type_from_code(sig_code),
            datatype,
            access,
            meta,
        });
    }

    Ok(Message::Announce(AnnounceMessage {
        namespace,
        signals,
        meta: None,
    }))
}

pub(super) fn decode_subscribe(buf: &mut &[u8]) -> Result<Message> {
    let id = try_get_u32(buf)?;
    let pattern = decode_string(buf)?;
    let type_mask = try_get_u8(buf)?;

    let mut types = Vec::new();
    if type_mask == 0xFF {
        // All types, leave empty to indicate all
    } else {
        if type_mask & 0x01 != 0 {
            types.push(SignalType::Param);
        }
        if type_mask & 0x02 != 0 {
            types.push(SignalType::Event);
        }
        if type_mask & 0x04 != 0 {
            types.push(SignalType::Stream);
        }
        if type_mask & 0x08 != 0 {
            types.push(SignalType::Gesture);
        }
        if type_mask & 0x10 != 0 {
            types.push(SignalType::Timeline);
        }
    }

    let opt_flags = try_get_u8(buf)?;
    let options = if opt_flags != 0 {
        let max_rate = if opt_flags & 0x01 != 0 {
            Some(try_get_u32(buf)?)
        } else {
            None
        };
        let epsilon = if opt_flags & 0x02 != 0 {
            Some(try_get_f64(buf)?)
        } else {
            None
        };
        let history = if opt_flags & 0x04 != 0 {
            Some(try_get_u32(buf)?)
        } else {
            None
        };
        let window = if opt_flags & 0x08 != 0 {
            Some(try_get_u32(buf)?)
        } else {
            None
        };

        // Written last so a decoder that predates it still finds the
        // options above at their offsets.
        let resume = if opt_flags & 0x10 != 0 {
            Some(try_get_u64(buf)?)
        } else {
            None
        };

        Some(SubscribeOptions {
            max_rate,
            epsilon,
            history,
            window,
            resume,
        })
    } else {
        None
    };

    Ok(Message::Subscribe(SubscribeMessage {
        id,
        pattern,
        types,
        options,
    }))
}

pub(super) fn decode_logged(buf: &mut &[u8]) -> Result<Message> {
    let seq = try_get_u64(buf)?;
    match decode_publish(buf)? {
        Message::Publish(publish) => Ok(Message::Logged(LoggedMessage { seq, publish })),
        _ => Err(Error::DecodeError(
            "LOGGED must carry a PUBLISH".to_string(),
        )),
    }
}

pub(super) fn decode_unsubscribe(buf: &mut &[u8]) -> Result<Message> {
    let id = try_get_u32(buf)?;
    Ok(Message::Unsubscribe(UnsubscribeMessage { id }))
}

pub(super) fn decode_get(buf: &mut &[u8]) -> Result<Message> {
    let address = decode_string(buf)?;
    let correlation_id = decode_correlation(buf)?;
    Ok(Message::Get(GetMessage {
        address,
        correlation_id,
    }))
}

pub(super) fn decode_snapshot(buf: &mut &[u8]) -> Result<Message> {
    let count = try_get_u16(buf)? as usize;
    let mut params = Vec::with_capacity(claimed(count, buf, 3));

    for _ in 0..count {
        let address = decode_string(buf)?;
        let vtype = try_get_u8(buf)?;
        let value = decode_value_data(buf, vtype)?;
        let revision = try_get_u64(buf)?;
        let opt_flags = try_get_u8(buf)?;

        let writer = if opt_flags & 0x01 != 0 {
            Some(decode_string(buf)?)
        } else {
            None
        };
        let timestamp = if opt_flags & 0x02 != 0 {
            Some(try_get_u64(buf)?)
        } else {
            None
        };

        params.push(ParamValue {
            address,
            value,
            revision,
            writer,
            timestamp,
        });
    }

    let correlation_id = decode_correlation(buf)?;
    Ok(Message::Snapshot(SnapshotMessage {
        params,
        correlation_id,
    }))
}

pub(super) fn decode_replay(buf: &mut &[u8]) -> Result<Message> {
    let flags = try_get_u8(buf)?;
    let has_from = (flags & 0x80) != 0;
    let has_to = (flags & 0x40) != 0;
    let has_limit = (flags & 0x20) != 0;

    let pattern = decode_string(buf)?;

    let from = if has_from {
        Some(try_get_u64(buf)?)
    } else {
        None
    };
    let to = if has_to {
        Some(try_get_u64(buf)?)
    } else {
        None
    };
    let limit = if has_limit {
        Some(try_get_u32(buf)?)
    } else {
        None
    };

    let type_mask = try_get_u8(buf)?;
    let mut types = Vec::new();
    if type_mask != 0xFF {
        if type_mask & 0x01 != 0 {
            types.push(SignalType::Param);
        }
        if type_mask & 0x02 != 0 {
            types.push(SignalType::Event);
        }
        if type_mask & 0x04 != 0 {
            types.push(SignalType::Stream);
        }
        if type_mask & 0x08 != 0 {
            types.push(SignalType::Gesture);
        }
        if type_mask & 0x10 != 0 {
            types.push(SignalType::Timeline);
        }
    }

    Ok(Message::Replay(ReplayMessage {
        pattern,
        from,
        to,
        limit,
        types,
    }))
}

pub(super) fn decode_federation_sync(buf: &mut &[u8]) -> Result<Message> {
    let op_byte = try_get_u8(buf)?;
    let op = match op_byte {
        0x01 => FederationOp::DeclareNamespaces,
        0x02 => FederationOp::RequestSync,
        0x03 => FederationOp::RevisionVector,
        0x04 => FederationOp::SyncComplete,
        _ => return Err(Error::DecodeError("unknown federation op".into())),
    };

    // Decode patterns
    let pattern_count = try_get_u16(buf)? as usize;
    let mut patterns = Vec::with_capacity(claimed(pattern_count, buf, 2));
    for _ in 0..pattern_count {
        patterns.push(decode_string(buf)?);
    }

    // Decode revisions map
    let revision_count = try_get_u16(buf)? as usize;
    let mut revisions = std::collections::HashMap::with_capacity(claimed(revision_count, buf, 10));
    for _ in 0..revision_count {
        let key = decode_string(buf)?;
        let val = try_get_u64(buf)?;
        revisions.insert(key, val);
    }

    // Flags: [has_since:1][has_origin:1][rsv:6]
    let flags = try_get_u8(buf)?;
    let since_revision = if flags & 0x80 != 0 {
        Some(try_get_u64(buf)?)
    } else {
        None
    };
    let origin = if flags & 0x40 != 0 {
        Some(decode_string(buf)?)
    } else {
        None
    };

    Ok(Message::FederationSync(FederationSyncMessage {
        op,
        patterns,
        revisions,
        since_revision,
        origin,
    }))
}

pub(super) fn decode_bundle(buf: &mut &[u8], depth: usize) -> Result<Message> {
    let flags = try_get_u8(buf)?;
    let has_ts = (flags & 0x80) != 0;
    let count = try_get_u16(buf)? as usize;

    let timestamp = if has_ts {
        Some(try_get_u64(buf)?)
    } else {
        None
    };

    let mut messages = Vec::with_capacity(claimed(count, buf, 2));
    for _ in 0..count {
        let len = try_get_u16(buf)? as usize;
        if buf.remaining() < len {
            return Err(Error::BufferTooSmall {
                needed: len,
                have: buf.remaining(),
            });
        }
        let inner_bytes = &buf[..len];
        buf.advance(len);
        messages.push(decode_v3_binary_at_depth(inner_bytes, depth + 1)?);
    }

    Ok(Message::Bundle(BundleMessage {
        timestamp,
        messages,
    }))
}

pub(super) fn decode_sync(buf: &mut &[u8]) -> Result<Message> {
    let flags = try_get_u8(buf)?;
    let t1 = try_get_u64(buf)?;
    let t2 = if flags & 0x01 != 0 {
        Some(try_get_u64(buf)?)
    } else {
        None
    };
    let t3 = if flags & 0x02 != 0 {
        Some(try_get_u64(buf)?)
    } else {
        None
    };

    Ok(Message::Sync(SyncMessage { t1, t2, t3 }))
}

pub(super) fn decode_ack(buf: &mut &[u8]) -> Result<Message> {
    let flags = try_get_u8(buf)?;

    let address = if flags & 0x01 != 0 {
        Some(decode_string(buf)?)
    } else {
        None
    };
    let revision = if flags & 0x02 != 0 {
        Some(try_get_u64(buf)?)
    } else {
        None
    };
    let locked = if flags & 0x04 != 0 {
        Some(try_get_u8(buf)? != 0)
    } else {
        None
    };
    let holder = if flags & 0x08 != 0 {
        Some(decode_string(buf)?)
    } else {
        None
    };
    let correlation_id = if flags & 0x10 != 0 {
        Some(try_get_u32(buf)?)
    } else {
        None
    };

    Ok(Message::Ack(AckMessage {
        address,
        revision,
        locked,
        holder,
        correlation_id,
    }))
}

pub(super) fn decode_error(buf: &mut &[u8]) -> Result<Message> {
    let code = try_get_u16(buf)?;
    let message = decode_string(buf)?;
    let flags = try_get_u8(buf)?;

    let address = if flags & 0x01 != 0 {
        Some(decode_string(buf)?)
    } else {
        None
    };
    let correlation_id = if flags & 0x02 != 0 {
        Some(try_get_u32(buf)?)
    } else {
        None
    };

    Ok(Message::Error(ErrorMessage {
        code,
        message,
        address,
        correlation_id,
    }))
}

pub(super) fn decode_query(buf: &mut &[u8]) -> Result<Message> {
    let pattern = decode_string(buf)?;
    Ok(Message::Query(QueryMessage { pattern }))
}

pub(super) fn decode_result(buf: &mut &[u8]) -> Result<Message> {
    let count = try_get_u16(buf)? as usize;
    let mut signals = Vec::with_capacity(claimed(count, buf, 3));

    for _ in 0..count {
        let address = decode_string(buf)?;
        let sig_code = try_get_u8(buf)?;
        let opt_flags = try_get_u8(buf)?;

        let datatype = if opt_flags & 0x01 != 0 {
            Some(decode_string(buf)?)
        } else {
            None
        };
        let access = if opt_flags & 0x02 != 0 {
            Some(decode_string(buf)?)
        } else {
            None
        };

        signals.push(SignalDefinition {
            address,
            signal_type: signal_type_from_code(sig_code),
            datatype,
            access,
            meta: None,
        });
    }

    Ok(Message::Result(ResultMessage { signals }))
}

//! Binary encoding of each message type.

use super::value::*;
use super::*;

pub(super) fn encode_message_to_buf(buf: &mut BytesMut, msg: &Message) -> Result<()> {
    match msg {
        Message::Hello(m) => encode_hello(buf, m),
        Message::Welcome(m) => encode_welcome(buf, m),
        Message::Announce(m) => encode_announce(buf, m),
        Message::Subscribe(m) => encode_subscribe(buf, m),
        Message::Unsubscribe(m) => encode_unsubscribe(buf, m),
        Message::Publish(m) => encode_publish(buf, m),
        Message::Set(m) => encode_set(buf, m),
        Message::Get(m) => encode_get(buf, m),
        Message::Snapshot(m) => encode_snapshot(buf, m),
        Message::Replay(m) => encode_replay(buf, m),
        Message::Logged(m) => {
            buf.put_u8(msg::LOGGED);
            buf.put_u64(m.seq);
            encode_publish_body(buf, &m.publish)
        }
        Message::FederationSync(m) => encode_federation_sync(buf, m),
        Message::Bundle(m) => encode_bundle(buf, m),
        Message::Sync(m) => encode_sync(buf, m),
        Message::Ping => {
            buf.put_u8(msg::PING);
            Ok(())
        }
        Message::Pong => {
            buf.put_u8(msg::PONG);
            Ok(())
        }
        Message::Ack(m) => encode_ack(buf, m),
        Message::Error(m) => encode_error(buf, m),
        Message::Query(m) => encode_query(buf, m),
        Message::Result(m) => encode_result(buf, m),
    }
}

/// SET (0x21) - Parameter Update
/// Flags: [has_rev:1][lock:1][unlock:1][rsv:1][vtype:4]
#[inline]
pub(super) fn encode_set(buf: &mut BytesMut, msg: &SetMessage) -> Result<()> {
    buf.put_u8(msg::SET);

    let vtype = value_type_code(&msg.value);
    let mut flags = vtype & 0x0F;
    if msg.revision.is_some() {
        flags |= 0x80;
    }
    if msg.lock {
        flags |= 0x40;
    }
    if msg.unlock {
        flags |= 0x20;
    }
    if msg.ttl.is_some() {
        flags |= 0x10;
    }
    buf.put_u8(flags);

    // Address
    encode_string(buf, &msg.address)?;

    // Value (type already in flags for simple types)
    encode_value_data(buf, &msg.value)?;

    // Optional revision
    if let Some(rev) = msg.revision {
        buf.put_u64(rev);
    }

    // Optional TTL
    if let Some(ttl) = msg.ttl {
        let raw = match ttl {
            Ttl::Never => 0u32,
            Ttl::Sliding(secs) => secs & 0x7FFF_FFFF,
            Ttl::Absolute(secs) => (secs & 0x7FFF_FFFF) | 0x8000_0000,
        };
        buf.put_u32(raw);
    }

    Ok(())
}

/// PUBLISH (0x20) - Event/Stream/Gesture
/// Flags: [sig_type:3][has_ts:1][has_id:1][phase:3]
pub(super) fn encode_publish(buf: &mut BytesMut, msg: &PublishMessage) -> Result<()> {
    buf.put_u8(msg::PUBLISH);
    encode_publish_body(buf, msg)
}

/// A PUBLISH without its type byte, shared with LOGGED.
pub(super) fn encode_publish_body(buf: &mut BytesMut, msg: &PublishMessage) -> Result<()> {
    let sig_code = msg.signal.map(signal_type_code).unwrap_or(sig::EVENT);
    let phase_code = msg.phase.map(gesture_phase_code).unwrap_or(phase::START);

    let mut flags: u8 = (sig_code & 0x07) << 5;
    if msg.timestamp.is_some() {
        flags |= 0x10;
    }
    if msg.id.is_some() {
        flags |= 0x08;
    }
    flags |= phase_code & 0x07;
    buf.put_u8(flags);

    // Address
    encode_string(buf, &msg.address)?;

    // Value/payload
    if let Some(ref value) = msg.value {
        buf.put_u8(1); // has value
        buf.put_u8(value_type_code(value));
        encode_value_data(buf, value)?;
    } else if let Some(ref payload) = msg.payload {
        buf.put_u8(1); // has payload
        buf.put_u8(value_type_code(payload));
        encode_value_data(buf, payload)?;
    } else if let Some(ref samples) = msg.samples {
        buf.put_u8(2); // has samples
        buf.put_u16(samples.len() as u16);
        for sample in samples {
            buf.put_f64(*sample);
        }
    } else if let Some(ref timeline) = msg.timeline {
        // A timeline travels as the value, a map.
        let value = timeline.to_value();
        buf.put_u8(1);
        buf.put_u8(value_type_code(&value));
        encode_value_data(buf, &value)?;
    } else {
        buf.put_u8(0); // no value
    }

    // Optional timestamp
    if let Some(ts) = msg.timestamp {
        buf.put_u64(ts);
    }

    // Optional gesture ID
    if let Some(id) = msg.id {
        buf.put_u32(id);
    }

    // Optional rate
    if let Some(rate) = msg.rate {
        buf.put_u32(rate);
    }

    Ok(())
}

/// HELLO (0x01)
pub(super) fn encode_hello(buf: &mut BytesMut, msg: &HelloMessage) -> Result<()> {
    buf.put_u8(msg::HELLO);
    buf.put_u8(msg.version);

    // Feature flags
    let mut features: u8 = 0;
    for f in &msg.features {
        match f.as_str() {
            "param" => features |= 0x80,
            "event" => features |= 0x40,
            "stream" => features |= 0x20,
            "gesture" => features |= 0x10,
            "timeline" => features |= 0x08,
            "federation" => features |= 0x04,
            "noack" => features |= 0x02,
            "notfound" => features |= 0x01,
            _ => {}
        }
    }
    buf.put_u8(features);

    // Name
    encode_string(buf, &msg.name)?;

    // Token (optional)
    if let Some(ref token) = msg.token {
        encode_string(buf, token)?;
    } else {
        buf.put_u16(0);
    }

    Ok(())
}

/// WELCOME (0x02)
pub(super) fn encode_welcome(buf: &mut BytesMut, msg: &WelcomeMessage) -> Result<()> {
    buf.put_u8(msg::WELCOME);
    buf.put_u8(msg.version);

    // Feature flags (as HELLO's up to 0x08; 0x02 is the router's event
    // log, 0x01 that it echoes a GET's correlation id)
    let mut features: u8 = 0;
    for f in &msg.features {
        match f.as_str() {
            "param" => features |= 0x80,
            "event" => features |= 0x40,
            "stream" => features |= 0x20,
            "gesture" => features |= 0x10,
            "timeline" => features |= 0x08,
            "resume" => features |= 0x02,
            "getid" => features |= 0x01,
            _ => {}
        }
    }
    buf.put_u8(features);

    // Server time
    buf.put_u64(msg.time);

    // Session ID
    encode_string(buf, &msg.session)?;

    // Server name
    encode_string(buf, &msg.name)?;

    // Token (optional)
    if let Some(ref token) = msg.token {
        encode_string(buf, token)?;
    } else {
        buf.put_u16(0);
    }

    Ok(())
}

/// ANNOUNCE (0x03)
pub(super) fn encode_announce(buf: &mut BytesMut, msg: &AnnounceMessage) -> Result<()> {
    buf.put_u8(msg::ANNOUNCE);

    encode_string(buf, &msg.namespace)?;
    buf.put_u16(msg.signals.len() as u16);

    for sig in &msg.signals {
        encode_string(buf, &sig.address)?;
        buf.put_u8(signal_type_code(sig.signal_type));

        // Optional fields flags
        let mut opt_flags: u8 = 0;
        if sig.datatype.is_some() {
            opt_flags |= 0x01;
        }
        if sig.access.is_some() {
            opt_flags |= 0x02;
        }
        if sig.meta.is_some() {
            opt_flags |= 0x04;
        }
        buf.put_u8(opt_flags);

        if let Some(ref dt) = sig.datatype {
            encode_string(buf, dt)?;
        }
        if let Some(ref access) = sig.access {
            encode_string(buf, access)?;
        }
        if let Some(ref meta) = sig.meta {
            // Encode meta as simple fields
            let mut meta_flags: u8 = 0;
            if meta.unit.is_some() {
                meta_flags |= 0x01;
            }
            if meta.range.is_some() {
                meta_flags |= 0x02;
            }
            if meta.default.is_some() {
                meta_flags |= 0x04;
            }
            if meta.description.is_some() {
                meta_flags |= 0x08;
            }
            buf.put_u8(meta_flags);

            if let Some(ref unit) = meta.unit {
                encode_string(buf, unit)?;
            }
            if let Some((min, max)) = meta.range {
                buf.put_f64(min);
                buf.put_f64(max);
            }
            if let Some(ref default) = meta.default {
                buf.put_u8(value_type_code(default));
                encode_value_data(buf, default)?;
            }
            if let Some(ref desc) = meta.description {
                encode_string(buf, desc)?;
            }
        }
    }

    Ok(())
}

/// SUBSCRIBE (0x10)
pub(super) fn encode_subscribe(buf: &mut BytesMut, msg: &SubscribeMessage) -> Result<()> {
    buf.put_u8(msg::SUBSCRIBE);
    buf.put_u32(msg.id);

    encode_string(buf, &msg.pattern)?;

    // Signal type filter as bitmask
    let mut type_mask: u8 = 0;
    if msg.types.is_empty() {
        type_mask = 0xFF; // All types
    } else {
        for t in &msg.types {
            match t {
                SignalType::Param => type_mask |= 0x01,
                SignalType::Event => type_mask |= 0x02,
                SignalType::Stream => type_mask |= 0x04,
                SignalType::Gesture => type_mask |= 0x08,
                SignalType::Timeline => type_mask |= 0x10,
            }
        }
    }
    buf.put_u8(type_mask);

    // Options
    if let Some(ref opts) = msg.options {
        let mut opt_flags: u8 = 0;
        if opts.max_rate.is_some() {
            opt_flags |= 0x01;
        }
        if opts.epsilon.is_some() {
            opt_flags |= 0x02;
        }
        if opts.history.is_some() {
            opt_flags |= 0x04;
        }
        if opts.window.is_some() {
            opt_flags |= 0x08;
        }
        if opts.resume.is_some() {
            opt_flags |= 0x10;
        }
        buf.put_u8(opt_flags);

        if let Some(rate) = opts.max_rate {
            buf.put_u32(rate);
        }
        if let Some(eps) = opts.epsilon {
            buf.put_f64(eps);
        }
        if let Some(hist) = opts.history {
            buf.put_u32(hist);
        }
        if let Some(win) = opts.window {
            buf.put_u32(win);
        }
        if let Some(resume) = opts.resume {
            buf.put_u64(resume);
        }
    } else {
        buf.put_u8(0); // No options
    }

    Ok(())
}

/// UNSUBSCRIBE (0x11)
pub(super) fn encode_unsubscribe(buf: &mut BytesMut, msg: &UnsubscribeMessage) -> Result<()> {
    buf.put_u8(msg::UNSUBSCRIBE);
    buf.put_u32(msg.id);
    Ok(())
}

/// GET (0x22)
pub(super) fn encode_get(buf: &mut BytesMut, msg: &GetMessage) -> Result<()> {
    buf.put_u8(msg::GET);
    encode_string(buf, &msg.address)?;
    encode_correlation(buf, msg.correlation_id);
    Ok(())
}

/// The `[flags:u8][correlation_id:u32]` that may end a GET or SNAPSHOT,
/// written only when there is an id, so a message without one is encoded
/// as 4.5 encodes it.
fn encode_correlation(buf: &mut BytesMut, correlation_id: Option<u32>) {
    if let Some(id) = correlation_id {
        buf.put_u8(0x01);
        buf.put_u32(id);
    }
}

/// SNAPSHOT (0x23)
pub(super) fn encode_snapshot(buf: &mut BytesMut, msg: &SnapshotMessage) -> Result<()> {
    buf.put_u8(msg::SNAPSHOT);
    buf.put_u16(msg.params.len() as u16);

    for param in &msg.params {
        encode_string(buf, &param.address)?;
        buf.put_u8(value_type_code(&param.value));
        encode_value_data(buf, &param.value)?;
        buf.put_u64(param.revision);

        let mut opt_flags: u8 = 0;
        if param.writer.is_some() {
            opt_flags |= 0x01;
        }
        if param.timestamp.is_some() {
            opt_flags |= 0x02;
        }
        buf.put_u8(opt_flags);

        if let Some(ref writer) = param.writer {
            encode_string(buf, writer)?;
        }
        if let Some(ts) = param.timestamp {
            buf.put_u64(ts);
        }
    }
    encode_correlation(buf, msg.correlation_id);

    Ok(())
}

/// REPLAY (0x24) - Journal replay request
/// Flags: [has_from:1][has_to:1][has_limit:1][rsv:5]
pub(super) fn encode_replay(buf: &mut BytesMut, msg: &ReplayMessage) -> Result<()> {
    buf.put_u8(msg::REPLAY);

    let mut flags: u8 = 0;
    if msg.from.is_some() {
        flags |= 0x80;
    }
    if msg.to.is_some() {
        flags |= 0x40;
    }
    if msg.limit.is_some() {
        flags |= 0x20;
    }
    buf.put_u8(flags);

    encode_string(buf, &msg.pattern)?;

    if let Some(from) = msg.from {
        buf.put_u64(from);
    }
    if let Some(to) = msg.to {
        buf.put_u64(to);
    }
    if let Some(limit) = msg.limit {
        buf.put_u32(limit);
    }

    // Signal type filter as bitmask (same format as SUBSCRIBE)
    let mut type_mask: u8 = 0;
    if msg.types.is_empty() {
        type_mask = 0xFF; // All types
    } else {
        for t in &msg.types {
            match t {
                SignalType::Param => type_mask |= 0x01,
                SignalType::Event => type_mask |= 0x02,
                SignalType::Stream => type_mask |= 0x04,
                SignalType::Gesture => type_mask |= 0x08,
                SignalType::Timeline => type_mask |= 0x10,
            }
        }
    }
    buf.put_u8(type_mask);

    Ok(())
}

/// FEDERATION_SYNC (0x04) - Router-to-router federation
/// Layout: [op:u8][pattern_count:u16][patterns...][revision_count:u16][revisions...][flags:u8][optional fields]
pub(super) fn encode_federation_sync(
    buf: &mut BytesMut,
    msg: &FederationSyncMessage,
) -> Result<()> {
    buf.put_u8(msg::FEDERATION_SYNC);
    buf.put_u8(msg.op as u8);

    // Encode patterns
    buf.put_u16(msg.patterns.len() as u16);
    for pattern in &msg.patterns {
        encode_string(buf, pattern)?;
    }

    // Encode revisions map
    buf.put_u16(msg.revisions.len() as u16);
    for (key, val) in &msg.revisions {
        encode_string(buf, key)?;
        buf.put_u64(*val);
    }

    // Flags: [has_since:1][has_origin:1][rsv:6]
    let mut flags: u8 = 0;
    if msg.since_revision.is_some() {
        flags |= 0x80;
    }
    if msg.origin.is_some() {
        flags |= 0x40;
    }
    buf.put_u8(flags);

    if let Some(since) = msg.since_revision {
        buf.put_u64(since);
    }
    if let Some(ref origin) = msg.origin {
        encode_string(buf, origin)?;
    }

    Ok(())
}

/// BUNDLE (0x30)
pub(super) fn encode_bundle(buf: &mut BytesMut, msg: &BundleMessage) -> Result<()> {
    buf.put_u8(msg::BUNDLE);

    let mut flags: u8 = 0;
    if msg.timestamp.is_some() {
        flags |= 0x80;
    }
    buf.put_u8(flags);

    buf.put_u16(msg.messages.len() as u16);

    if let Some(ts) = msg.timestamp {
        buf.put_u64(ts);
    }

    // Each message prefixed with length
    for inner_msg in &msg.messages {
        let mut inner_buf = BytesMut::with_capacity(64);
        encode_message_to_buf(&mut inner_buf, inner_msg)?;
        buf.put_u16(inner_buf.len() as u16);
        buf.extend_from_slice(&inner_buf);
    }

    Ok(())
}

/// SYNC (0x40)
pub(super) fn encode_sync(buf: &mut BytesMut, msg: &SyncMessage) -> Result<()> {
    buf.put_u8(msg::SYNC);

    let mut flags: u8 = 0;
    if msg.t2.is_some() {
        flags |= 0x01;
    }
    if msg.t3.is_some() {
        flags |= 0x02;
    }
    buf.put_u8(flags);

    buf.put_u64(msg.t1);
    if let Some(t2) = msg.t2 {
        buf.put_u64(t2);
    }
    if let Some(t3) = msg.t3 {
        buf.put_u64(t3);
    }

    Ok(())
}

/// ACK (0x50)
pub(super) fn encode_ack(buf: &mut BytesMut, msg: &AckMessage) -> Result<()> {
    buf.put_u8(msg::ACK);

    let mut flags: u8 = 0;
    if msg.address.is_some() {
        flags |= 0x01;
    }
    if msg.revision.is_some() {
        flags |= 0x02;
    }
    if msg.locked.is_some() {
        flags |= 0x04;
    }
    if msg.holder.is_some() {
        flags |= 0x08;
    }
    if msg.correlation_id.is_some() {
        flags |= 0x10;
    }
    buf.put_u8(flags);

    if let Some(ref addr) = msg.address {
        encode_string(buf, addr)?;
    }
    if let Some(rev) = msg.revision {
        buf.put_u64(rev);
    }
    if let Some(locked) = msg.locked {
        buf.put_u8(if locked { 1 } else { 0 });
    }
    if let Some(ref holder) = msg.holder {
        encode_string(buf, holder)?;
    }
    if let Some(corr) = msg.correlation_id {
        buf.put_u32(corr);
    }

    Ok(())
}

/// ERROR (0x51)
pub(super) fn encode_error(buf: &mut BytesMut, msg: &ErrorMessage) -> Result<()> {
    buf.put_u8(msg::ERROR);
    buf.put_u16(msg.code);
    encode_string(buf, &msg.message)?;

    let mut flags: u8 = 0;
    if msg.address.is_some() {
        flags |= 0x01;
    }
    if msg.correlation_id.is_some() {
        flags |= 0x02;
    }
    buf.put_u8(flags);

    if let Some(ref addr) = msg.address {
        encode_string(buf, addr)?;
    }
    if let Some(corr) = msg.correlation_id {
        buf.put_u32(corr);
    }

    Ok(())
}

/// QUERY (0x60)
pub(super) fn encode_query(buf: &mut BytesMut, msg: &QueryMessage) -> Result<()> {
    buf.put_u8(msg::QUERY);
    encode_string(buf, &msg.pattern)?;
    Ok(())
}

/// RESULT (0x61)
pub(super) fn encode_result(buf: &mut BytesMut, msg: &ResultMessage) -> Result<()> {
    buf.put_u8(msg::RESULT);
    buf.put_u16(msg.signals.len() as u16);

    for sig in &msg.signals {
        encode_string(buf, &sig.address)?;
        buf.put_u8(signal_type_code(sig.signal_type));

        let mut opt_flags: u8 = 0;
        if sig.datatype.is_some() {
            opt_flags |= 0x01;
        }
        if sig.access.is_some() {
            opt_flags |= 0x02;
        }
        buf.put_u8(opt_flags);

        if let Some(ref dt) = sig.datatype {
            encode_string(buf, dt)?;
        }
        if let Some(ref access) = sig.access {
            encode_string(buf, access)?;
        }
    }

    Ok(())
}

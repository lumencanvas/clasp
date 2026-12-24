//! The few MQTT 3.1.1 packets the comparison needs, all QoS 0: CONNECT,
//! SUBSCRIBE and PUBLISH out; CONNACK, SUBACK, PUBLISH and PINGRESP in.

use anyhow::{bail, Result};

/// CONNECT with a clean session and keepalive off, so the broker never
/// times a quiet client out and the client sends no PINGREQ.
pub fn connect(client_id: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + client_id.len());
    string(&mut body, "MQTT");
    body.push(4); // protocol level 3.1.1
    body.push(0x02); // clean session
    body.extend_from_slice(&0u16.to_be_bytes()); // keepalive off
    string(&mut body, client_id);
    packet(0x10, &body)
}

pub fn subscribe(packet_id: u16, filter: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(5 + filter.len());
    body.extend_from_slice(&packet_id.to_be_bytes());
    string(&mut body, filter);
    body.push(0); // QoS 0
    packet(0x82, &body)
}

pub fn publish(topic: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(2 + topic.len() + payload.len());
    string(&mut body, topic);
    body.extend_from_slice(payload);
    packet(0x30, &body)
}

/// A packet read from the broker.
#[derive(Debug, PartialEq)]
pub enum Incoming<'a> {
    ConnAck { code: u8 },
    Publish { payload: &'a [u8] },
    Other,
}

/// The first whole packet in `buf` and its length, or `None` if more bytes
/// are needed.
pub fn parse(buf: &[u8]) -> Result<Option<(Incoming<'_>, usize)>> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let (mut len, mut shift, mut at) = (0usize, 0, 1);
    loop {
        let Some(&byte) = buf.get(at) else {
            return Ok(None);
        };
        len |= usize::from(byte & 0x7f) << shift;
        at += 1;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 21 {
            bail!("MQTT remaining length too long");
        }
    }
    let end = at + len;
    if buf.len() < end {
        return Ok(None);
    }
    let body = &buf[at..end];
    let packet = match buf[0] >> 4 {
        2 if body.len() >= 2 => Incoming::ConnAck { code: body[1] },
        3 => {
            if body.len() < 2 {
                bail!("short PUBLISH");
            }
            let topic_len = usize::from(u16::from_be_bytes([body[0], body[1]]));
            let mut start = 2 + topic_len;
            if (buf[0] >> 1) & 0x03 > 0 {
                start += 2; // packet id, QoS above 0
            }
            if body.len() < start {
                bail!("short PUBLISH");
            }
            Incoming::Publish {
                payload: &body[start..],
            }
        }
        _ => Incoming::Other,
    };
    Ok(Some((packet, end)))
}

fn string(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn packet(header: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(header);
    let mut len = body.len();
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_publish_reads_back_and_lengths_span_bytes() {
        let payload = vec![7u8; 300];
        let frame = publish("bench/room/1", &payload);
        assert_eq!(frame[1] & 0x80, 0x80, "300 bytes need two length bytes");
        let (packet, used) = parse(&frame).unwrap().unwrap();
        assert_eq!(used, frame.len());
        assert_eq!(packet, Incoming::Publish { payload: &payload });
        assert!(parse(&frame[..frame.len() - 1]).unwrap().is_none());
    }

    #[test]
    fn connack_and_others() {
        let (p, _) = parse(&[0x20, 2, 0, 5]).unwrap().unwrap();
        assert_eq!(p, Incoming::ConnAck { code: 5 });
        let (p, used) = parse(&[0x90, 3, 0, 1, 0]).unwrap().unwrap();
        assert_eq!((p, used), (Incoming::Other, 5));
    }
}

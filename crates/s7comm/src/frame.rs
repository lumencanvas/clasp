//! How S7comm travels on TCP: RFC 1006 frames (TPKT) carrying ISO 8073
//! class 0 transport units (COTP). A connection opens with a connect
//! request naming the two ends' TSAPs, and each S7comm message then goes
//! in data units, split across several when it is bigger than the
//! connection's TPDU size.

use tokio::io::{AsyncRead, AsyncReadExt};

use crate::error::Error;

/// The TPDU size asked for, as its code: 2^10, 1024 bytes.
pub(crate) const TPDU_CODE: u8 = 0x0A;

/// The most a message put back together from its data units may be.
const MOST_MESSAGE: usize = 64 * 1024;

const CONNECT_REQUEST: u8 = 0xE0;
const CONNECT_CONFIRM: u8 = 0xD0;
const DATA: u8 = 0xF0;
const DISCONNECT_REQUEST: u8 = 0x80;
const DISCONNECT_CONFIRM: u8 = 0xC0;
const ERROR: u8 = 0x70;

/// A COTP transport unit.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Cotp {
    ConnectRequest {
        src_ref: u16,
        calling: Option<u16>,
        called: Option<u16>,
        tpdu: Option<u8>,
    },
    ConnectConfirm {
        tpdu: Option<u8>,
    },
    Data {
        last: bool,
        payload: Vec<u8>,
    },
    /// A disconnect request or confirm, or an error unit: the other end
    /// will not go on.
    Refused(&'static str),
}

fn tpkt(cotp: &[u8]) -> Vec<u8> {
    let len = cotp.len() + 4;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&[3, 0]);
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(cotp);
    out
}

fn connect(code: u8, dst_ref: u16, src_ref: u16, tpdu: u8, calling: u16, called: u16) -> Vec<u8> {
    let mut cotp = vec![17, code];
    cotp.extend_from_slice(&dst_ref.to_be_bytes());
    cotp.extend_from_slice(&src_ref.to_be_bytes());
    cotp.extend_from_slice(&[0, 0xC0, 1, tpdu, 0xC1, 2]);
    cotp.extend_from_slice(&calling.to_be_bytes());
    cotp.extend_from_slice(&[0xC2, 2]);
    cotp.extend_from_slice(&called.to_be_bytes());
    tpkt(&cotp)
}

/// A connect request from TSAP `calling` (ours) to `called` (the PLC's).
pub(crate) fn connect_request(calling: u16, called: u16) -> Vec<u8> {
    connect(CONNECT_REQUEST, 0, 1, TPDU_CODE, calling, called)
}

/// The confirm of a connect request whose source reference was `dst_ref`.
#[cfg(feature = "server")]
pub(crate) fn connect_confirm(dst_ref: u16, tpdu: u8, calling: u16, called: u16) -> Vec<u8> {
    connect(CONNECT_CONFIRM, dst_ref, 0x0044, tpdu, calling, called)
}

/// The size a TPDU size code gives, in bytes.
pub(crate) fn tpdu_size(code: u8) -> usize {
    1 << code.clamp(7, 13)
}

/// `payload` in data units of at most `tpdu` bytes each, header included.
pub(crate) fn data(payload: &[u8], tpdu: usize) -> Vec<u8> {
    let room = tpdu.saturating_sub(3).max(1);
    let mut out = Vec::with_capacity(payload.len() + 7);
    let mut chunks = payload.chunks(room).peekable();
    loop {
        let chunk = chunks.next().unwrap_or(&[]);
        let last = chunks.peek().is_none();
        let mut cotp = vec![2, DATA, if last { 0x80 } else { 0x00 }];
        cotp.extend_from_slice(chunk);
        out.extend_from_slice(&tpkt(&cotp));
        if last {
            return out;
        }
    }
}

/// The transport unit in a frame's body.
pub(crate) fn parse(bytes: &[u8]) -> Result<Cotp, Error> {
    let bad = |why: &str| Error::Protocol(format!("COTP: {why}"));
    let li = usize::from(*bytes.first().ok_or_else(|| bad("an empty frame"))?);
    if li < 2 || li >= bytes.len() {
        return Err(bad("a header longer than its frame"));
    }
    let header = &bytes[1..=li];
    match header[0] & 0xF0 {
        DATA => Ok(Cotp::Data {
            last: header[1] & 0x80 != 0,
            payload: bytes[li + 1..].to_vec(),
        }),
        CONNECT_REQUEST | CONNECT_CONFIRM if li >= 6 => {
            let (mut calling, mut called, mut tpdu) = (None, None, None);
            let mut params = &header[6..];
            while params.len() >= 2 {
                let (code, len) = (params[0], usize::from(params[1]));
                let Some(value) = params.get(2..2 + len) else {
                    return Err(bad("a parameter longer than its header"));
                };
                match (code, value) {
                    (0xC0, [size]) => tpdu = Some(*size),
                    (0xC1, [hi, lo]) => calling = Some(u16::from_be_bytes([*hi, *lo])),
                    (0xC2, [hi, lo]) => called = Some(u16::from_be_bytes([*hi, *lo])),
                    _ => {}
                }
                params = &params[2 + len..];
            }
            Ok(if header[0] & 0xF0 == CONNECT_REQUEST {
                Cotp::ConnectRequest {
                    src_ref: u16::from_be_bytes([header[3], header[4]]),
                    calling,
                    called,
                    tpdu,
                }
            } else {
                Cotp::ConnectConfirm { tpdu }
            })
        }
        DISCONNECT_REQUEST | DISCONNECT_CONFIRM => Ok(Cotp::Refused("it disconnected")),
        ERROR => Ok(Cotp::Refused("it sent a COTP error")),
        code => Err(bad(&format!("an unknown unit 0x{code:02X}"))),
    }
}

/// One frame's body.
pub(crate) async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>, Error> {
    let mut head = [0u8; 4];
    r.read_exact(&mut head).await?;
    if head[0] != 3 {
        return Err(Error::Protocol("not an RFC 1006 frame".into()));
    }
    let len = usize::from(u16::from_be_bytes([head[2], head[3]]));
    if len < 7 {
        return Err(Error::Protocol(format!("a frame of {len} bytes")));
    }
    let mut body = vec![0; len - 4];
    r.read_exact(&mut body).await?;
    Ok(body)
}

/// One message: data units up to the last.
pub(crate) async fn read_message<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>, Error> {
    let mut message = Vec::new();
    loop {
        match parse(&read_frame(r).await?)? {
            Cotp::Data { last, payload } => {
                message.extend_from_slice(&payload);
                if message.len() > MOST_MESSAGE {
                    return Err(Error::Protocol("a message over 64 KiB".into()));
                }
                if last {
                    return Ok(message);
                }
            }
            Cotp::Refused(why) => {
                return Err(Error::Io(std::io::Error::new(
                    std::io::ErrorKind::ConnectionAborted,
                    format!("the PLC closed the connection: {why}"),
                )))
            }
            other => {
                return Err(Error::Protocol(format!(
                    "{other:?} where data was expected"
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connect_request_names_both_tsaps() {
        // Rack 0, slot 2, as a PG: the request every S7 tool sends.
        assert_eq!(
            connect_request(0x0100, 0x0102),
            [
                0x03, 0x00, 0x00, 0x16, 0x11, 0xE0, 0x00, 0x00, 0x00, 0x01, 0x00, 0xC0, 0x01, 0x0A,
                0xC1, 0x02, 0x01, 0x00, 0xC2, 0x02, 0x01, 0x02
            ]
        );
        assert_eq!(
            parse(&connect_request(0x0100, 0x0102)[4..]).unwrap(),
            Cotp::ConnectRequest {
                src_ref: 1,
                calling: Some(0x0100),
                called: Some(0x0102),
                tpdu: Some(TPDU_CODE)
            }
        );
    }

    #[tokio::test]
    async fn a_message_bigger_than_a_unit_goes_in_several() {
        let payload: Vec<u8> = (0..=255).cycle().take(1000).collect();
        let frames = data(&payload, 128);
        assert_eq!(frames.len(), 1000 + 8 * 7, "125 bytes in each of 8 units");
        let mut reader = frames.as_slice();
        assert_eq!(read_message(&mut reader).await.unwrap(), payload);
        assert!(reader.is_empty());
        let mut empty = data(&[], 1024);
        assert_eq!(empty, [3, 0, 0, 7, 2, 0xF0, 0x80]);
        assert!(read_message(&mut empty.as_slice())
            .await
            .unwrap()
            .is_empty());
        empty[0] = 4;
        assert!(read_message(&mut empty.as_slice()).await.is_err());
    }

    #[tokio::test]
    async fn a_disconnect_in_place_of_data_closes_the_connection() {
        let frame = tpkt(&[6, 0x80, 0, 1, 0, 0x44, 0]);
        let err = read_message(&mut frame.as_slice()).await.unwrap_err();
        assert!(matches!(err, Error::Io(_)), "{err:?}");
    }
}

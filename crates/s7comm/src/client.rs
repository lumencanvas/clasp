//! A connection to one CPU, one request at a time.

use std::io::ErrorKind;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs};

use crate::address::MAX_OFFSET;
use crate::area::Area;
use crate::error::{Error, ItemError};
use crate::frame::{self, Cotp};
use crate::pdu::{self, Spec};
use crate::plan;

/// The TCP port S7comm listens on.
pub const PORT: u16 = 102;

/// What the PLC takes a connection for. Each kind has its own number of
/// connections, set in the CPU's properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionType {
    /// A programming device: what STEP 7 and most tools connect as.
    Pg = 1,
    /// An operator panel.
    Op = 2,
    /// S7 basic communication.
    Basic = 3,
}

impl ConnectionType {
    /// The PLC's TSAP for its CPU in `rack` and `slot`.
    pub fn tsap(self, rack: u8, slot: u8) -> u16 {
        (self as u16) << 8 | u16::from(rack & 0x07) << 5 | u16::from(slot & 0x1F)
    }
}

/// How to connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// This end's TSAP: 0x0100 for most PLCs.
    pub local_tsap: u16,
    /// The PLC's TSAP, which names the CPU: see [`ConnectionType::tsap`].
    pub remote_tsap: u16,
    /// The PDU size asked for. The PLC agrees to this or less: 240 for an
    /// S7-300 or S7-1200, 480 or 960 for bigger CPUs.
    pub pdu_size: u16,
    /// How long connecting, and each request, may take.
    pub timeout: Duration,
}

impl Options {
    /// For the CPU in `rack` and `slot`, as a programming device: rack 0,
    /// slot 1 for an S7-1200 or S7-1500; slot 2 for an S7-300.
    pub fn rack_slot(rack: u8, slot: u8) -> Options {
        Options::tsaps(0x0100, ConnectionType::Pg.tsap(rack, slot))
    }

    /// With both TSAPs given, as a LOGO! or an S7-200 needs.
    pub fn tsaps(local_tsap: u16, remote_tsap: u16) -> Options {
        Options {
            local_tsap,
            remote_tsap,
            pdu_size: 960,
            timeout: Duration::from_secs(5),
        }
    }

    pub fn timeout(mut self, timeout: Duration) -> Options {
        self.timeout = timeout;
        self
    }
}

/// One read: `len` bytes of `area` from byte `start`, or for timers and
/// counters `len` of them from number `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    pub area: Area,
    pub start: u32,
    pub len: u32,
}

/// One write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write<'a> {
    /// Bytes from byte `start`; for timers and counters, two bytes each
    /// from number `start`.
    Bytes {
        area: Area,
        start: u32,
        data: &'a [u8],
    },
    /// One bit, on its own: the rest of its byte is left as it is.
    Bit {
        area: Area,
        byte: u32,
        bit: u8,
        value: bool,
    },
}

/// A connection to a CPU.
///
/// A read or write of several items goes in as few requests as the PDU
/// allows, and an item bigger than a request in several pieces (which,
/// for a write, then does not land all at once). When a request fails
/// partway (a timeout, a dropped link, an answer that is not S7comm), the
/// connection's state is unknown and every later call returns
/// [`Error::Closed`]: connect again.
pub struct Client<S = TcpStream> {
    stream: S,
    pdu: u16,
    tpdu: usize,
    next_ref: u16,
    timeout: Duration,
    broken: bool,
}

impl Client<TcpStream> {
    /// Connect to the PLC at `addr` (port [`PORT`]).
    pub async fn connect(addr: impl ToSocketAddrs, options: Options) -> Result<Client, Error> {
        let stream = tokio::time::timeout(options.timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| Error::Timeout(options.timeout))??;
        stream.set_nodelay(true)?;
        Client::handshake(stream, options).await
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    /// Open S7comm on a stream already connected to the PLC: the transport
    /// connection, then the PDU size.
    pub async fn handshake(mut stream: S, options: Options) -> Result<Client<S>, Error> {
        let timeout = options.timeout;
        tokio::time::timeout(timeout, async move {
            let request = frame::connect_request(options.local_tsap, options.remote_tsap);
            stream.write_all(&request).await?;
            let tpdu = match frame::read_frame(&mut stream).await {
                Ok(body) => match frame::parse(&body)? {
                    Cotp::ConnectConfirm { tpdu } => tpdu.map_or(1024, frame::tpdu_size),
                    Cotp::Refused(why) => return Err(Error::Refused(why.into())),
                    other => {
                        return Err(Error::Protocol(format!(
                            "{other:?} in place of a connect confirm"
                        )))
                    }
                },
                Err(Error::Io(e)) if closed(e.kind()) => {
                    return Err(Error::Refused("it closed the connection".into()))
                }
                Err(e) => return Err(e),
            };
            let mut client = Client {
                stream,
                pdu: options.pdu_size,
                tpdu,
                next_ref: 0,
                timeout,
                broken: false,
            };
            let (params, _) = client.exchange(&pdu::setup(options.pdu_size), &[]).await?;
            let size = pdu::setup_size(&params)?;
            if size < 64 {
                return Err(Error::Protocol(format!("a PDU of {size} bytes")));
            }
            client.pdu = size;
            Ok(client)
        })
        .await
        .map_err(|_| Error::Timeout(timeout))?
    }

    /// The PDU size the PLC agreed to.
    pub fn pdu_size(&self) -> u16 {
        self.pdu
    }

    /// Read each of `reads`: its bytes, or why the PLC refused it.
    pub async fn read(&mut self, reads: &[Read]) -> Result<Vec<Result<Vec<u8>, ItemError>>, Error> {
        for r in reads {
            check(r.area, r.start, r.len, false)?;
        }
        let sizes: Vec<(u32, u32)> = reads
            .iter()
            .map(|r| (r.len * r.area.unit(), r.area.unit()))
            .collect();
        let mut out: Vec<Result<Vec<u8>, ItemError>> = sizes
            .iter()
            .map(|(len, _)| Ok(Vec::with_capacity(*len as usize)))
            .collect();
        for request in plan::reads(&sizes, self.pdu) {
            let specs: Vec<Spec> = request
                .iter()
                .map(|part| {
                    let r = reads[part.item];
                    let unit = r.area.unit();
                    Spec::bytes(
                        r.area,
                        r.start + part.offset / unit,
                        (part.len / unit) as u16,
                    )
                })
                .collect();
            let (_, data) = self.exchange(&pdu::items(pdu::READ, &specs), &[]).await?;
            let answers =
                pdu::read_answer(&data, specs.len()).inspect_err(|_| self.broken = true)?;
            for (part, answer) in request.iter().zip(answers) {
                match (&mut out[part.item], answer) {
                    (Ok(bytes), Ok(got)) => {
                        let Some(got) = got.get(..part.len as usize) else {
                            self.broken = true;
                            return Err(Error::Protocol(format!(
                                "{} bytes in answer to a read of {}",
                                got.len(),
                                part.len
                            )));
                        };
                        bytes.extend_from_slice(got);
                    }
                    (slot @ Ok(_), Err(refused)) => *slot = Err(refused),
                    (Err(_), _) => {}
                }
            }
        }
        Ok(out)
    }

    /// Write each of `writes`: for each, whether the PLC took it.
    pub async fn write(
        &mut self,
        writes: &[Write<'_>],
    ) -> Result<Vec<Result<(), ItemError>>, Error> {
        let mut sizes = Vec::with_capacity(writes.len());
        for w in writes {
            sizes.push(match *w {
                Write::Bytes { area, start, data } => {
                    let unit = area.unit();
                    if !(data.len() as u32).is_multiple_of(unit) {
                        return Err(Error::Invalid(format!(
                            "{} take two bytes each",
                            area.name()
                        )));
                    }
                    check(area, start, data.len() as u32 / unit, true)?;
                    (data.len() as u32, unit)
                }
                Write::Bit {
                    area, byte, bit, ..
                } => {
                    if bit > 7 || area.unit() != 1 {
                        return Err(Error::Invalid(format!("no bit {bit} of {area}{byte}")));
                    }
                    check(area, byte, 1, true)?;
                    (1, 1)
                }
            });
        }
        let mut out = vec![Ok(()); writes.len()];
        for request in plan::writes(&sizes, self.pdu) {
            let mut specs = Vec::with_capacity(request.len());
            let mut data = Vec::new();
            for (i, part) in request.iter().enumerate() {
                let last = i + 1 == request.len();
                match writes[part.item] {
                    Write::Bytes {
                        area,
                        start,
                        data: bytes,
                    } => {
                        let unit = area.unit();
                        specs.push(Spec::bytes(
                            area,
                            start + part.offset / unit,
                            (part.len / unit) as u16,
                        ));
                        let piece = &bytes[part.offset as usize..(part.offset + part.len) as usize];
                        let transport = if unit == 1 {
                            pdu::DATA_BYTES
                        } else {
                            pdu::DATA_OCTETS
                        };
                        pdu::put_data(&mut data, 0, transport, piece, last);
                    }
                    Write::Bit {
                        area,
                        byte,
                        bit,
                        value,
                    } => {
                        specs.push(Spec::bit(area, byte, bit));
                        pdu::put_data(&mut data, 0, pdu::DATA_BIT, &[u8::from(value)], last);
                    }
                }
            }
            let (_, answer) = self
                .exchange(&pdu::items(pdu::WRITE, &specs), &data)
                .await?;
            let codes =
                pdu::write_answer(&answer, specs.len()).inspect_err(|_| self.broken = true)?;
            for (part, code) in request.iter().zip(codes) {
                if out[part.item].is_ok() {
                    out[part.item] = code;
                }
            }
        }
        Ok(out)
    }

    /// `len` bytes of `area` from `start` (timers or counters from number
    /// `start`, two bytes each).
    pub async fn read_area(&mut self, area: Area, start: u32, len: u32) -> Result<Vec<u8>, Error> {
        let mut answers = self.read(&[Read { area, start, len }]).await?;
        answers.pop().expect("one answer").map_err(Error::Item)
    }

    /// Bit `bit` of byte `byte`.
    pub async fn read_bit(&mut self, area: Area, byte: u32, bit: u8) -> Result<bool, Error> {
        if bit > 7 {
            return Err(Error::Invalid(format!("no bit {bit} of a byte")));
        }
        Ok(self.read_area(area, byte, 1).await?[0] >> bit & 1 == 1)
    }

    pub async fn write_area(&mut self, area: Area, start: u32, data: &[u8]) -> Result<(), Error> {
        let mut answers = self.write(&[Write::Bytes { area, start, data }]).await?;
        answers.pop().expect("one answer").map_err(Error::Item)
    }

    pub async fn write_bit(
        &mut self,
        area: Area,
        byte: u32,
        bit: u8,
        value: bool,
    ) -> Result<(), Error> {
        let write = Write::Bit {
            area,
            byte,
            bit,
            value,
        };
        let mut answers = self.write(&[write]).await?;
        answers.pop().expect("one answer").map_err(Error::Item)
    }

    /// Send a job and take the PLC's answer: its parameters and data.
    async fn exchange(&mut self, params: &[u8], data: &[u8]) -> Result<(Vec<u8>, Vec<u8>), Error> {
        if self.broken {
            return Err(Error::Closed);
        }
        self.next_ref = self.next_ref.wrapping_add(1).max(1);
        let pdu_ref = self.next_ref;
        let frames = frame::data(&pdu::job(pdu_ref, params, data), self.tpdu);
        let stream = &mut self.stream;
        let answer = tokio::time::timeout(self.timeout, async {
            stream.write_all(&frames).await?;
            frame::read_message(stream).await
        })
        .await
        .unwrap_or(Err(Error::Timeout(self.timeout)))
        .and_then(|answer| {
            let pdu = pdu::parse(&answer)?;
            if !matches!(pdu.rosctr, pdu::ACK_DATA | 0x02) || pdu.pdu_ref != pdu_ref {
                return Err(Error::Protocol(format!(
                    "a message of type {} numbered {} in answer to job {pdu_ref}",
                    pdu.rosctr, pdu.pdu_ref
                )));
            }
            Ok((pdu.error, pdu.params.to_vec(), pdu.data.to_vec()))
        });
        match answer {
            Ok((Some(refused), _, _)) => Err(Error::Rejected(refused)),
            Ok((None, params, data)) => Ok((params, data)),
            Err(e) => {
                self.broken = true;
                Err(e)
            }
        }
    }
}

fn closed(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
    )
}

/// Refuses a read or write no item can name.
fn check(area: Area, start: u32, len: u32, writing: bool) -> Result<(), Error> {
    match (area, writing) {
        (Area::PeripheralInputs, true) => {
            return Err(Error::Invalid("peripheral inputs are only read".into()))
        }
        (Area::PeripheralOutputs, false) => {
            return Err(Error::Invalid(
                "peripheral outputs are only written: read the outputs (Q)".into(),
            ))
        }
        _ => {}
    }
    if len == 0 {
        return Err(Error::Invalid("nothing to read or write".into()));
    }
    let last = match area {
        Area::Timers | Area::Counters => u32::from(u16::MAX),
        _ => MAX_OFFSET,
    };
    match start.checked_add(len - 1) {
        Some(end) if end <= last => Ok(()),
        _ => Err(Error::Invalid(format!(
            "{area}: {len} from {start} runs past the last S7comm can address"
        ))),
    }
}

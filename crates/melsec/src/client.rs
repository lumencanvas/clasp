//! A connection to one PLC, one request at a time.

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs, UdpSocket};
use tokio::time::Instant;

use crate::device::{Device, Series, MAX_Q_NUMBER};
use crate::error::Error;
use crate::frame::{self, Code, Frame, Head, Reader, Target};

/// The most words one batch read or write moves.
pub const MAX_WORDS: u32 = 960;
/// The most bits one batch read or write moves.
pub const MAX_BITS: u32 = 7168;

/// How requests travel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Transport {
    #[default]
    Tcp,
    Udp,
}

/// How to talk to the PLC: these must match its Ethernet settings for the
/// port, which open it for MC protocol (SLMP) with a code and a protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub transport: Transport,
    pub frame: Frame,
    pub code: Code,
    pub series: Series,
    pub target: Target,
    /// How long connecting, and each request, may take. The PLC is told to
    /// give up on a request in half of it, so its own error comes back.
    pub timeout: Duration,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            transport: Transport::Tcp,
            frame: Frame::E3,
            code: Code::Binary,
            series: Series::Q,
            target: Target::default(),
            timeout: Duration::from_secs(3),
        }
    }
}

impl Options {
    /// The monitoring timer, in the 250 ms units the PLC counts.
    fn timer(&self) -> u16 {
        let units = self.timeout.as_millis() / 2 / 250;
        units.clamp(1, u128::from(u16::MAX)) as u16
    }
}

enum Link {
    Tcp(TcpStream),
    Udp(UdpSocket),
}

/// A connection to a PLC.
///
/// A read or write longer than one request takes ([`MAX_WORDS`],
/// [`MAX_BITS`]) goes in several, which for a write do not land all at
/// once. When a request fails partway (a timeout, a dropped link, an
/// answer that is not MC protocol), every later call returns
/// [`Error::Closed`]: connect again.
pub struct Client {
    link: Link,
    options: Options,
    serial: u16,
    broken: bool,
}

impl Client {
    /// Connect to the PLC at `addr`, the port its Ethernet settings open
    /// for MC protocol.
    pub async fn connect(addr: impl ToSocketAddrs, options: Options) -> Result<Client, Error> {
        let link = tokio::time::timeout(options.timeout, async {
            match options.transport {
                Transport::Tcp => {
                    let stream = TcpStream::connect(addr).await?;
                    stream.set_nodelay(true)?;
                    Ok::<_, std::io::Error>(Link::Tcp(stream))
                }
                Transport::Udp => {
                    let peer = tokio::net::lookup_host(addr).await?.next().ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::NotFound, "no such host")
                    })?;
                    let local = if peer.is_ipv4() {
                        "0.0.0.0:0"
                    } else {
                        "[::]:0"
                    };
                    let socket = UdpSocket::bind(local).await?;
                    socket.connect(peer).await?;
                    Ok(Link::Udp(socket))
                }
            }
        })
        .await
        .map_err(|_| Error::Timeout(options.timeout))??;
        Ok(Client {
            link,
            options,
            serial: 0,
            broken: false,
        })
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    /// `count` words of `device` from point `number`. A bit device is read
    /// sixteen points to a word, the lowest in bit 0.
    pub async fn read_words(
        &mut self,
        device: Device,
        number: u32,
        count: u32,
    ) -> Result<Vec<u16>, Error> {
        let mut out = Vec::with_capacity(count as usize);
        let step = if device.is_bit() { 16 } else { 1 };
        for (at, n) in pieces(number, count, MAX_WORDS, step)? {
            self.check(device, at, n * step)?;
            let data = self
                .device_request(frame::READ, false, device, at, n as u16, |_| {})
                .await?;
            out.extend(Reader::new(self.options.code, &data).words(n as usize)?);
        }
        Ok(out)
    }

    /// `count` points of bit device `device` from point `number`.
    pub async fn read_bits(
        &mut self,
        device: Device,
        number: u32,
        count: u32,
    ) -> Result<Vec<bool>, Error> {
        if !device.is_bit() {
            return Err(Error::Invalid(format!(
                "{device} holds words: read them with read_words"
            )));
        }
        let mut out = Vec::with_capacity(count as usize);
        for (at, n) in pieces(number, count, MAX_BITS, 1)? {
            self.check(device, at, n)?;
            let data = self
                .device_request(frame::READ, true, device, at, n as u16, |_| {})
                .await?;
            out.extend(Reader::new(self.options.code, &data).bits(n as usize)?);
        }
        Ok(out)
    }

    /// Write `words` to `device` from point `number`.
    pub async fn write_words(
        &mut self,
        device: Device,
        number: u32,
        words: &[u16],
    ) -> Result<(), Error> {
        let step = if device.is_bit() { 16 } else { 1 };
        let mut done = 0usize;
        for (at, n) in pieces(number, words.len() as u32, MAX_WORDS, step)? {
            self.check(device, at, n * step)?;
            let chunk = &words[done..done + n as usize];
            self.device_request(frame::WRITE, false, device, at, n as u16, |w| {
                w.words(chunk)
            })
            .await?;
            done += n as usize;
        }
        Ok(())
    }

    /// Write `bits` to bit device `device` from point `number`.
    pub async fn write_bits(
        &mut self,
        device: Device,
        number: u32,
        bits: &[bool],
    ) -> Result<(), Error> {
        if !device.is_bit() {
            return Err(Error::Invalid(format!(
                "{device} holds words: write them with write_words"
            )));
        }
        let mut done = 0usize;
        for (at, n) in pieces(number, bits.len() as u32, MAX_BITS, 1)? {
            self.check(device, at, n)?;
            let chunk = &bits[done..done + n as usize];
            self.device_request(frame::WRITE, true, device, at, n as u16, |w| w.bits(chunk))
                .await?;
            done += n as usize;
        }
        Ok(())
    }

    /// The CPU's model name (`Q03UDVCPU`, `FX5U-32MT/ES`) and model code.
    pub async fn type_name(&mut self) -> Result<(String, u16), Error> {
        let data = self.request(frame::TYPE_NAME, 0, |_| {}).await?;
        // Sixteen characters of name, then the model code.
        let name = data
            .get(..16)
            .ok_or_else(|| Error::Protocol("the model name is cut short".into()))?;
        let code = Reader::new(self.options.code, &data[16..]).word()?;
        Ok((text(name), code))
    }

    /// Whether the series reaches `count` points of `device` at `number`.
    fn check(&self, device: Device, number: u32, count: u32) -> Result<(), Error> {
        let series = self.options.series;
        if device.needs_extended() && !series.extended() {
            return Err(Error::Invalid(format!(
                "{device} is reached with series iqr"
            )));
        }
        let last = number.saturating_add(count.saturating_sub(1));
        if last > MAX_Q_NUMBER && !series.extended() {
            return Err(Error::Invalid(format!(
                "{device}{last} is past {MAX_Q_NUMBER}, which needs series iqr"
            )));
        }
        Ok(())
    }

    async fn device_request(
        &mut self,
        command: u16,
        bits: bool,
        device: Device,
        number: u32,
        points: u16,
        data: impl FnOnce(&mut frame::Writer),
    ) -> Result<Vec<u8>, Error> {
        let series = self.options.series;
        let sub = frame::subcommand(bits, series.extended());
        self.request(command, sub, |w| {
            w.device(device, number, series);
            w.word(points);
            data(w);
        })
        .await
    }

    /// Send one request and give the data of its answer.
    async fn request(
        &mut self,
        command: u16,
        sub: u16,
        body: impl FnOnce(&mut frame::Writer),
    ) -> Result<Vec<u8>, Error> {
        if self.broken {
            return Err(Error::Closed);
        }
        self.serial = self.serial.wrapping_add(1);
        let head = Head {
            frame: self.options.frame,
            serial: self.serial,
            target: self.options.target,
        };
        let timer = self.options.timer();
        let request = frame::build(self.options.code, head, false, |w| {
            w.word(timer);
            w.word(command);
            w.word(sub);
            body(w);
        });
        let deadline = Instant::now() + self.options.timeout;
        let answer = match self.exchange(&request, deadline).await {
            Ok(answer) => answer,
            Err(e) => {
                self.broken = true;
                return Err(e);
            }
        };
        let mut r = Reader::new(self.options.code, &answer);
        let end = r.word()?;
        if end != 0 {
            return Err(Error::Refused(end));
        }
        Ok(r.rest().to_vec())
    }

    /// Send `request` and give what follows the length in its answer.
    async fn exchange(&mut self, request: &[u8], deadline: Instant) -> Result<Vec<u8>, Error> {
        let code = self.options.code;
        let frame = self.options.frame;
        let serial = self.serial;
        let timeout = self.options.timeout;
        let late = || Error::Timeout(timeout);
        match &mut self.link {
            Link::Tcp(stream) => {
                tokio::time::timeout_at(deadline, stream.write_all(request))
                    .await
                    .map_err(|_| late())??;
                let mut head = vec![0u8; frame::head_len(code, frame)];
                tokio::time::timeout_at(deadline, stream.read_exact(&mut head))
                    .await
                    .map_err(|_| late())??;
                let len = frame::declared_len(code, &head)?;
                let mut whole = head;
                whole.resize(whole.len() + len, 0);
                let at = whole.len() - len;
                tokio::time::timeout_at(deadline, stream.read_exact(&mut whole[at..]))
                    .await
                    .map_err(|_| late())??;
                let (head, answer, rest) = frame::parse(code, &whole)?;
                if !answer || head.frame != frame || (frame == Frame::E4 && head.serial != serial) {
                    return Err(Error::Protocol(
                        "it is not the answer to the request".into(),
                    ));
                }
                Ok(rest.to_vec())
            }
            Link::Udp(socket) => {
                tokio::time::timeout_at(deadline, socket.send(request))
                    .await
                    .map_err(|_| late())??;
                let mut buf = vec![0u8; 8192];
                loop {
                    let n = tokio::time::timeout_at(deadline, socket.recv(&mut buf))
                        .await
                        .map_err(|_| late())??;
                    // A late answer to an earlier request is passed over.
                    let Ok((head, true, rest)) = frame::parse(code, &buf[..n]) else {
                        continue;
                    };
                    if head.frame != frame || (frame == Frame::E4 && head.serial != serial) {
                        continue;
                    }
                    return Ok(rest.to_vec());
                }
            }
        }
    }
}

/// `count` points from `number` in pieces of at most `most` units, each
/// unit `step` points.
fn pieces(number: u32, count: u32, most: u32, step: u32) -> Result<Vec<(u32, u32)>, Error> {
    if count == 0 {
        return Err(Error::Invalid("no points asked for".into()));
    }
    let mut out = Vec::new();
    let mut done = 0;
    while done < count {
        let n = (count - done).min(most);
        let at = number
            .checked_add(done * step)
            .ok_or_else(|| Error::Invalid("past the last device number".into()))?;
        out.push((at, n));
        done += n;
    }
    Ok(out)
}

/// A model name: ASCII, padded with spaces or zeros.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_end_matches([' ', '\0'])
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_reads_go_in_pieces() {
        assert_eq!(
            pieces(100, 2000, 960, 1).unwrap(),
            [(100, 960), (1060, 960), (2020, 80)]
        );
        assert_eq!(pieces(0, 70, 64, 16).unwrap(), [(0, 64), (1024, 6)]);
        assert!(pieces(0, 0, 960, 1).is_err());
    }

    #[test]
    fn the_plc_gives_up_first() {
        let o = Options::default();
        assert_eq!(o.timer(), 6, "1.5 s in 250 ms units");
    }
}

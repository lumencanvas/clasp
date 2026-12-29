//! A connection to one PLC, one request at a time.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs, UdpSocket};
use tokio::time::Instant;

use crate::area::Area;
use crate::error::Error;
use crate::frame::{self, Node};

/// The most words or bits one read moves.
pub const MAX_READ: u32 = 999;
/// The most words or bits one write moves.
pub const MAX_WRITE: u32 = 996;

/// How requests travel. Omron's Ethernet ports take FINS on port 9600 over
/// both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Transport {
    /// FINS/UDP: every frame a datagram. Every Omron Ethernet port takes
    /// it, and it is what CX-Programmer uses by default.
    #[default]
    Udp,
    /// FINS/TCP: the PLC gives this computer a node number when it
    /// connects. A CS1, CJ1, CJ2, CP1, NJ or NX port with FINS/TCP on.
    Tcp,
}

/// How to reach the PLC's CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub transport: Transport,
    /// The PLC's FINS network: 0 for the one it is on.
    pub network: u8,
    /// The PLC's FINS node number. Left out, FINS/TCP is told it when it
    /// connects, and FINS/UDP takes the last number of the PLC's IP
    /// address, as an Omron port set for automatic address conversion
    /// does.
    pub node: Option<u8>,
    /// The unit in the PLC: 0 for the CPU.
    pub unit: u8,
    /// This computer's node number. Left out, FINS/TCP is given one, and
    /// FINS/UDP takes the last number of this computer's IP address.
    pub local_node: Option<u8>,
    /// How long connecting, and each request, may take.
    pub timeout: Duration,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            transport: Transport::Udp,
            network: 0,
            node: None,
            unit: 0,
            local_node: None,
            timeout: Duration::from_secs(3),
        }
    }
}

/// What the CPU says it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    /// Its model, such as `CJ2M-CPU31`.
    pub model: String,
    /// Its version, such as `02.00`.
    pub version: String,
}

enum Link {
    Tcp(TcpStream),
    Udp(UdpSocket),
}

/// A connection to a PLC.
///
/// A read or write longer than one request takes ([`MAX_READ`],
/// [`MAX_WRITE`]) goes in several, which for a write do not land all at
/// once. When a request fails partway (a timeout, a dropped link, an
/// answer that is not FINS), every later call returns [`Error::Closed`]:
/// connect again.
pub struct Client {
    link: Link,
    options: Options,
    plc: Node,
    local: Node,
    sid: u8,
    broken: bool,
}

impl Client {
    /// Connect to the PLC at `addr`, `host:9600` unless its port was set
    /// to another.
    pub async fn connect(addr: impl ToSocketAddrs, options: Options) -> Result<Client, Error> {
        let late = || Error::Timeout(options.timeout);
        tokio::time::timeout(options.timeout, Client::open(addr, options))
            .await
            .map_err(|_| late())?
    }

    async fn open(addr: impl ToSocketAddrs, options: Options) -> Result<Client, Error> {
        let peer = tokio::net::lookup_host(addr)
            .await?
            .next()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such host"))?;
        let mut plc = Node {
            network: options.network,
            node: options.node.unwrap_or_else(|| last_number(peer.ip())),
            unit: options.unit,
        };
        let mut local = Node::default();
        let link = match options.transport {
            Transport::Udp => {
                let socket = UdpSocket::bind(if peer.is_ipv4() {
                    "0.0.0.0:0"
                } else {
                    "[::]:0"
                })
                .await?;
                socket.connect(peer).await?;
                local.node = options
                    .local_node
                    .unwrap_or_else(|| local_number(&socket, peer));
                Link::Udp(socket)
            }
            Transport::Tcp => {
                let mut stream = TcpStream::connect(peer).await?;
                stream.set_nodelay(true)?;
                let asked = u32::from(options.local_node.unwrap_or(0));
                stream
                    .write_all(&frame::tcp(frame::TCP_NODE_REQUEST, &asked.to_be_bytes()))
                    .await?;
                let (command, error, payload) = read_tcp(&mut stream).await?;
                if error != 0 {
                    return Err(Error::TcpRefused(error));
                }
                if command != frame::TCP_NODE_ANSWER || payload.len() < 8 {
                    return Err(Error::Protocol(
                        "the PLC did not give this computer a node number".into(),
                    ));
                }
                local.node = payload[3];
                if options.node.is_none() {
                    plc.node = payload[7];
                }
                Link::Tcp(stream)
            }
        };
        Ok(Client {
            link,
            options,
            plc,
            local,
            sid: 0,
            broken: false,
        })
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    /// The PLC's node and this computer's, as the frames carry them.
    pub fn nodes(&self) -> (Node, Node) {
        (self.plc, self.local)
    }

    /// `count` words of `area` from `word`. For timers and counters,
    /// their present values.
    pub async fn read_words(
        &mut self,
        area: Area,
        word: u32,
        count: u32,
    ) -> Result<Vec<u16>, Error> {
        let mut out = Vec::with_capacity(count as usize);
        for (at, n) in pieces(word, count, MAX_READ)? {
            let data = self
                .memory(
                    frame::MEMORY_READ,
                    area.word_code(),
                    area.base() + at,
                    0,
                    n,
                    &[],
                )
                .await?;
            if data.len() < n as usize * 2 {
                return Err(Error::Protocol(format!(
                    "{} bytes for {n} words",
                    data.len()
                )));
            }
            out.extend(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .take(n as usize)
                    .map(|w| u16::from_be_bytes(*w)),
            );
        }
        Ok(out)
    }

    /// Write `words` to `area` from `word`.
    pub async fn write_words(&mut self, area: Area, word: u32, words: &[u16]) -> Result<(), Error> {
        let mut done = 0usize;
        for (at, n) in pieces(word, words.len() as u32, MAX_WRITE)? {
            let data: Vec<u8> = words[done..done + n as usize]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect();
            self.memory(
                frame::MEMORY_WRITE,
                area.word_code(),
                area.base() + at,
                0,
                n,
                &data,
            )
            .await?;
            done += n as usize;
        }
        Ok(())
    }

    /// `count` bits of `area` from bit `bit` of `word`, running on into
    /// the next words. For timers and counters, the completion flags of
    /// `count` of them from number `word` (`bit` is 0).
    pub async fn read_bits(
        &mut self,
        area: Area,
        word: u32,
        bit: u8,
        count: u32,
    ) -> Result<Vec<bool>, Error> {
        let code = bit_code(area)?;
        let mut out = Vec::with_capacity(count as usize);
        for (at, n) in pieces(linear(area, word, bit)?, count, MAX_READ)? {
            let (word, bit) = split(area, at);
            let data = self
                .memory(frame::MEMORY_READ, code, area.base() + word, bit, n, &[])
                .await?;
            if data.len() < n as usize {
                return Err(Error::Protocol(format!(
                    "{} bytes for {n} bits",
                    data.len()
                )));
            }
            out.extend(data.iter().take(n as usize).map(|b| *b & 1 != 0));
        }
        Ok(out)
    }

    /// Write `bits` to `area` from bit `bit` of `word`.
    pub async fn write_bits(
        &mut self,
        area: Area,
        word: u32,
        bit: u8,
        bits: &[bool],
    ) -> Result<(), Error> {
        let code = bit_code(area)?;
        let mut done = 0usize;
        for (at, n) in pieces(linear(area, word, bit)?, bits.len() as u32, MAX_WRITE)? {
            let (word, bit) = split(area, at);
            let data: Vec<u8> = bits[done..done + n as usize]
                .iter()
                .map(|b| u8::from(*b))
                .collect();
            self.memory(frame::MEMORY_WRITE, code, area.base() + word, bit, n, &data)
                .await?;
            done += n as usize;
        }
        Ok(())
    }

    /// The CPU's model and version.
    pub async fn controller(&mut self) -> Result<Controller, Error> {
        let data = self.request(frame::CONTROLLER_READ, &[0]).await?;
        let field = |range: std::ops::Range<usize>| {
            data.get(range)
                .map(text)
                .ok_or_else(|| Error::Protocol("the controller data is cut short".into()))
        };
        Ok(Controller {
            model: field(0..20)?,
            version: field(20..40)?,
        })
    }

    async fn memory(
        &mut self,
        command: u16,
        code: u8,
        word: u32,
        bit: u8,
        count: u32,
        data: &[u8],
    ) -> Result<Vec<u8>, Error> {
        if word > 0xFFFF {
            return Err(Error::Invalid(format!("word {word} is past FINS's 65535")));
        }
        let mut body = Vec::with_capacity(6 + data.len());
        frame::address(&mut body, code, word, bit);
        body.extend_from_slice(&(count as u16).to_be_bytes());
        body.extend_from_slice(data);
        self.request(command, &body).await
    }

    /// Send one command and give the data of its answer.
    async fn request(&mut self, command: u16, body: &[u8]) -> Result<Vec<u8>, Error> {
        if self.broken {
            return Err(Error::Closed);
        }
        self.sid = self.sid.wrapping_add(1);
        let request = frame::command(self.plc, self.local, self.sid, command, body);
        let deadline = Instant::now() + self.options.timeout;
        let answer = match self.exchange(&request, command, deadline).await {
            Ok(answer) => answer,
            Err(e) => {
                self.broken = true;
                return Err(e);
            }
        };
        if answer.end != 0 {
            return Err(Error::Refused(answer.end));
        }
        Ok(answer.data)
    }

    /// Send `request` and give its answer.
    async fn exchange(
        &mut self,
        request: &[u8],
        command: u16,
        deadline: Instant,
    ) -> Result<frame::Frame, Error> {
        let sid = self.sid;
        let timeout = self.options.timeout;
        let late = || Error::Timeout(timeout);
        let ours = |f: &frame::Frame| f.answer && f.sid == sid && f.command == command;
        match &mut self.link {
            Link::Tcp(stream) => {
                tokio::time::timeout_at(
                    deadline,
                    stream.write_all(&frame::tcp(frame::TCP_FRAME, request)),
                )
                .await
                .map_err(|_| late())??;
                let (kind, error, payload) = tokio::time::timeout_at(deadline, read_tcp(stream))
                    .await
                    .map_err(|_| late())??;
                if error != 0 {
                    return Err(Error::TcpRefused(error));
                }
                let answer = frame::parse(&payload)?;
                if kind != frame::TCP_FRAME || !ours(&answer) {
                    return Err(Error::Protocol(
                        "it is not the answer to the request".into(),
                    ));
                }
                Ok(answer)
            }
            Link::Udp(socket) => {
                tokio::time::timeout_at(deadline, socket.send(request))
                    .await
                    .map_err(|_| late())??;
                let mut buf = vec![0u8; 4096];
                loop {
                    let n = tokio::time::timeout_at(deadline, socket.recv(&mut buf))
                        .await
                        .map_err(|_| late())??;
                    // A late answer to an earlier request is passed over.
                    match frame::parse(&buf[..n]) {
                        Ok(answer) if ours(&answer) => return Ok(answer),
                        _ => continue,
                    }
                }
            }
        }
    }
}

/// One FINS/TCP message: its command, error and what follows.
async fn read_tcp(stream: &mut TcpStream) -> Result<(u32, u32, Vec<u8>), Error> {
    let mut head = [0u8; frame::TCP_HEADER_LEN];
    stream.read_exact(&mut head).await?;
    let (len, command, error) = frame::tcp_header(&head)?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    Ok((command, error, payload))
}

/// The area's bit code, or why it has none.
fn bit_code(area: Area) -> Result<u8, Error> {
    area.bit_code().ok_or_else(|| {
        Error::Invalid(format!(
            "the {} has no bit access: name its bank, such as E0_",
            area.describe()
        ))
    })
}

/// A bit as a count from bit 0 of word 0, or for timers and counters, the
/// flag's number.
fn linear(area: Area, word: u32, bit: u8) -> Result<u32, Error> {
    if bit > 15 {
        return Err(Error::Invalid(format!("bit {bit} is past 15")));
    }
    if area.flags() {
        if bit != 0 {
            return Err(Error::Invalid(
                "a timer or counter has one flag, bit 0".into(),
            ));
        }
        return Ok(word);
    }
    word.checked_mul(16)
        .map(|at| at + u32::from(bit))
        .ok_or_else(|| Error::Invalid(format!("word {word} is past FINS's 65535")))
}

/// The word and bit of a count from [`linear`].
fn split(area: Area, at: u32) -> (u32, u8) {
    if area.flags() {
        (at, 0)
    } else {
        (at / 16, (at % 16) as u8)
    }
}

/// `count` items from `start` in pieces of at most `most`.
fn pieces(start: u32, count: u32, most: u32) -> Result<Vec<(u32, u32)>, Error> {
    if count == 0 {
        return Err(Error::Invalid("nothing asked for".into()));
    }
    let mut out = Vec::new();
    let mut done = 0;
    while done < count {
        let n = (count - done).min(most);
        out.push((start + done, n));
        done += n;
    }
    Ok(out)
}

/// The last number of an IPv4 address, as automatic address conversion
/// takes a node number from it.
fn last_number(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(v4) => v4.octets()[3],
        IpAddr::V6(v6) => v6.octets()[15],
    }
}

/// This computer's node number for FINS/UDP: the last number of the
/// address it reaches the PLC from, unless that is the PLC's own (a PLC
/// on the same machine, in tests).
fn local_number(socket: &UdpSocket, peer: SocketAddr) -> u8 {
    let ours = socket
        .local_addr()
        .map(|a| last_number(a.ip()))
        .unwrap_or(0);
    match ours {
        0 | 255 => 254,
        n if n == last_number(peer.ip()) => n.wrapping_add(1).max(1),
        n => n,
    }
}

/// A model name or version: ASCII, padded with spaces or zeros.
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
            pieces(100, 2000, 999).unwrap(),
            [(100, 999), (1099, 999), (2098, 2)]
        );
        assert!(pieces(0, 0, 999).is_err());
    }

    #[test]
    fn bits_run_on_into_the_next_word() {
        let at = linear(Area::Work, 10, 14).unwrap();
        assert_eq!(split(Area::Work, at + 3), (11, 1));
        assert_eq!(linear(Area::Timer, 5, 0).unwrap(), 5);
        assert_eq!(split(Area::Timer, 7), (7, 0));
        assert!(linear(Area::Timer, 5, 1).is_err());
    }

    #[test]
    fn node_numbers_come_from_ip_addresses() {
        assert_eq!(last_number("192.168.250.1".parse().unwrap()), 1);
        assert_eq!(last_number("10.0.0.39".parse().unwrap()), 39);
    }
}

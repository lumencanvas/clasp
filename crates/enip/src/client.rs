//! A session with a device, and requests to the controller behind it,
//! one at a time.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs};

use crate::cip::{self, service, Reply};
use crate::connection::{self, Ids, KEEP, LARGE, SMALL};
use crate::data::{split_typed, Type, Value};
use crate::encap::{self, command, item};
use crate::error::{Error, Status};
use crate::path::{Route, TagPath};

/// The TCP port EtherNet/IP explicit messages use.
pub const PORT: u16 = 44818;

/// A single read gathers at most this much, fragment by fragment.
const MOST: usize = 16 << 20;
/// Tags whose sizes are remembered, for planning batches.
const REMEMBERED: usize = 10_000;
/// Bytes kept free in each message, for the wrapping around it.
pub(crate) const MARGIN: usize = 32;

/// How requests reach the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Messaging {
    /// Over a CIP connection, as HMIs talk: Large Forward Open (messages
    /// of 4002 bytes), else Forward Open (504). A controller that takes no
    /// connection, or has none free, is talked to unconnected instead.
    Connected,
    /// Each request on its own, in messages of 504 bytes.
    Unconnected,
}

/// How to connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// From the device connected to, to the controller.
    pub route: Route,
    pub messaging: Messaging,
    /// How long connecting, and each request, may take.
    pub timeout: Duration,
}

impl Options {
    /// The controller in `slot` of the chassis the Ethernet module (or
    /// the controller's own port) is in: slot 0 for a CompactLogix, the
    /// CPU's slot for a ControlLogix.
    pub fn slot(slot: u8) -> Options {
        Options::route(Route::backplane(slot))
    }

    /// The device connected to answers itself: a Micro800, or a device
    /// that is not behind a backplane.
    pub fn direct() -> Options {
        Options::route(Route::direct())
    }

    pub fn route(route: Route) -> Options {
        Options {
            route,
            messaging: Messaging::Connected,
            timeout: Duration::from_secs(5),
        }
    }

    pub fn messaging(mut self, messaging: Messaging) -> Options {
        self.messaging = messaging;
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Options {
        self.timeout = timeout;
        self
    }
}

/// What the controller says it is: its Identity object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub vendor: u16,
    pub device_type: u16,
    pub product_code: u16,
    /// Major and minor revision: a Logix controller's firmware.
    pub revision: (u8, u8),
    pub status: u16,
    pub serial: u32,
    /// Such as `1769-L33ER/A LOGIX5333ER`.
    pub product_name: String,
}

impl Identity {
    pub(crate) fn parse(data: &[u8]) -> Option<Identity> {
        let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?));
        let len = usize::from(*data.get(14)?);
        let name = data.get(15..15 + len)?;
        Some(Identity {
            vendor: u16_at(0)?,
            device_type: u16_at(2)?,
            product_code: u16_at(4)?,
            revision: (*data.get(6)?, *data.get(7)?),
            status: u16_at(8)?,
            serial: u32::from_le_bytes(data.get(10..14)?.try_into().ok()?),
            product_name: name.iter().map(|&b| char::from(b)).collect(),
        })
    }

    #[cfg(feature = "server")]
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for n in [self.vendor, self.device_type, self.product_code] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[self.revision.0, self.revision.1]);
        out.extend_from_slice(&self.status.to_le_bytes());
        out.extend_from_slice(&self.serial.to_le_bytes());
        let name: Vec<u8> = self.product_name.chars().map(|c| c as u8).collect();
        out.push(name.len() as u8);
        out.extend_from_slice(&name);
        out
    }
}

/// The status and data of a reply, as [`Client::request`] gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: Status,
    pub data: Vec<u8>,
}

enum Link {
    Unconnected,
    Connected(Connection),
}

struct Connection {
    ids: Ids,
    /// The connection ID to send on, which the controller chose.
    o_t: u32,
    seq: u16,
    large: bool,
}

/// A session with an EtherNet/IP device, and the controller behind it.
///
/// One request is in flight at a time. When one fails partway (a
/// timeout, a dropped link, an answer that is not EtherNet/IP), the
/// session's state is unknown and every later call returns
/// [`Error::Closed`]: connect again. A refusal ([`Error::Rejected`])
/// leaves it working.
pub struct Client<S = TcpStream> {
    stream: S,
    session: u32,
    context: u64,
    timeout: Duration,
    route: Route,
    link: Link,
    broken: bool,
    used: Instant,
    identity: Option<Identity>,
    /// Each tag's type and the bytes of its reply, as last read.
    pub(crate) known: HashMap<Vec<u8>, (Type, usize)>,
    /// Whether the controller takes Multiple Service Packet.
    pub(crate) batches: bool,
}

/// `work`, or a timeout after `timeout`.
pub(crate) async fn within<T>(
    timeout: Duration,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::time::timeout(timeout, work)
        .await
        .unwrap_or(Err(Error::Timeout(timeout)))
}

impl Client<TcpStream> {
    /// Connect to the device at `addr` (port [`PORT`]), and through it to
    /// the controller `options` routes to.
    pub async fn connect(addr: impl ToSocketAddrs, options: Options) -> Result<Client, Error> {
        let stream = within(options.timeout, async {
            Ok(TcpStream::connect(addr).await?)
        })
        .await?;
        stream.set_nodelay(true)?;
        Client::open(stream, options).await
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    /// Open a session on a stream already connected to the device:
    /// register it, open a CIP connection if asked, and read the
    /// controller's identity, which also proves the route.
    pub async fn open(stream: S, options: Options) -> Result<Client<S>, Error> {
        let mut client = Client {
            stream,
            session: 0,
            context: 0,
            timeout: options.timeout,
            route: options.route,
            link: Link::Unconnected,
            broken: false,
            used: Instant::now(),
            identity: None,
            known: HashMap::new(),
            batches: true,
        };
        within(client.timeout, client.register()).await?;
        if options.messaging == Messaging::Connected {
            client.link = client.open_connection().await?;
        }
        client.identity = client.read_identity().await?;
        Ok(client)
    }

    /// How requests reach the controller now: connected may have fallen
    /// back to unconnected.
    pub fn messaging(&self) -> Messaging {
        match self.link {
            Link::Connected(_) => Messaging::Connected,
            Link::Unconnected => Messaging::Unconnected,
        }
    }

    /// The most bytes one message carries.
    pub fn size(&self) -> usize {
        match &self.link {
            Link::Connected(c) if c.large => usize::from(LARGE),
            _ => usize::from(SMALL),
        }
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    /// The controller's identity, read when the session opened.
    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// Whether an earlier failure left the session unusable.
    pub fn is_closed(&self) -> bool {
        self.broken
    }

    /// Send any CIP request to the controller: `service` on the object
    /// `path` names (whole 16-bit words), with `data`. A refusal is in the
    /// answer's status, not an error.
    pub async fn request(
        &mut self,
        service: u8,
        path: &[u8],
        data: &[u8],
    ) -> Result<Answer, Error> {
        if path.len() % 2 == 1 {
            return Err(Error::Invalid("a CIP path is whole 16-bit words".into()));
        }
        if path.len() > crate::path::MOST_PATH {
            return Err(Error::Invalid("a CIP path is at most 510 bytes".into()));
        }
        let reply = self.call(&cip::request(service, path, data)).await?;
        let reply = Reply::to(&reply, service)?;
        Ok(Answer {
            status: reply.status,
            data: reply.data.to_vec(),
        })
    }

    /// The value of `tag`, such as `Speed`, `Motor[2].Amps` or `Flags.3`.
    pub async fn read(&mut self, tag: &str) -> Result<Value, Error> {
        self.read_tag(&TagPath::parse(tag)?).await
    }

    pub async fn read_tag(&mut self, tag: &TagPath) -> Result<Value, Error> {
        let (ty, data) = self.read_elements(tag, 1).await?;
        finish(tag, ty, &data)
    }

    /// `count` elements of an array from the one `tag` names, as their
    /// type and their bytes, in as many fragments as they take.
    pub async fn read_elements(
        &mut self,
        tag: &TagPath,
        count: u16,
    ) -> Result<(Type, Vec<u8>), Error> {
        let path = tag.segments();
        let reply = self
            .call(&cip::request(service::READ_TAG, path, &count.to_le_bytes()))
            .await?;
        let reply = Reply::to(&reply, service::READ_TAG)?;
        let mut more = more(&reply.status)?;
        let (ty, chunk) = split_typed(reply.data).map_err(Error::Protocol)?;
        let mut data = chunk.to_vec();
        while more {
            if data.len() > MOST {
                return Err(Error::Protocol(format!("a tag of more than {MOST} bytes")));
            }
            let mut ask = count.to_le_bytes().to_vec();
            ask.extend_from_slice(&(data.len() as u32).to_le_bytes());
            let reply = self
                .call(&cip::request(service::READ_FRAGMENTED, path, &ask))
                .await?;
            let reply = Reply::to(&reply, service::READ_FRAGMENTED)?;
            more = self::more(&reply.status)?;
            let (_, chunk) = split_typed(reply.data).map_err(Error::Protocol)?;
            if chunk.is_empty() && more {
                return Err(Error::Protocol("a fragment with no data".into()));
            }
            data.extend_from_slice(chunk);
        }
        if count == 1 {
            self.learn(path, ty, data.len());
        }
        Ok((ty, data))
    }

    /// Remember a tag's type and how big its reply is.
    pub(crate) fn learn(&mut self, path: &[u8], ty: Type, len: usize) {
        if self.known.len() >= REMEMBERED && !self.known.contains_key(path) {
            self.known.clear();
        }
        let typed = if matches!(ty, Type::Struct(_)) { 4 } else { 2 };
        self.known.insert(path.to_vec(), (ty, typed + len));
    }

    /// Write `value` to `tag`. A value must be of the tag's own type, as
    /// the controller refuses any other; a bit (`Flags.3`) takes a BOOL
    /// and is written on its own, leaving the rest of its integer as it
    /// is.
    pub async fn write(&mut self, tag: &str, value: &Value) -> Result<(), Error> {
        self.write_tag(&TagPath::parse(tag)?, value).await
    }

    pub async fn write_tag(&mut self, tag: &TagPath, value: &Value) -> Result<(), Error> {
        if let Some(bit) = tag.bit() {
            let Value::Bool(on) = value else {
                return Err(Error::Invalid(format!("{tag} is a bit: it takes a BOOL")));
            };
            return self.write_bit(tag, bit, *on).await;
        }
        let (code, data) = value.encode();
        let room = self.size().saturating_sub(MARGIN + tag.segments().len());
        if code.len() + 2 + data.len() <= room {
            let mut ask = code;
            ask.extend_from_slice(&1u16.to_le_bytes());
            ask.extend_from_slice(&data);
            let reply = self
                .call(&cip::request(service::WRITE_TAG, tag.segments(), &ask))
                .await?;
            Reply::to(&reply, service::WRITE_TAG)?.ok()?;
            return Ok(());
        }
        // Too big for one message: in pieces, at offsets of whole 8 bytes.
        let piece = room.saturating_sub(code.len() + 6) & !7;
        if piece == 0 {
            return Err(Error::Invalid(format!(
                "{tag}'s name leaves no room for its value"
            )));
        }
        for (i, part) in data.chunks(piece).enumerate() {
            let mut ask = code.clone();
            ask.extend_from_slice(&1u16.to_le_bytes());
            ask.extend_from_slice(&((i * piece) as u32).to_le_bytes());
            ask.extend_from_slice(part);
            let reply = self
                .call(&cip::request(
                    service::WRITE_FRAGMENTED,
                    tag.segments(),
                    &ask,
                ))
                .await?;
            Reply::to(&reply, service::WRITE_FRAGMENTED)?.ok()?;
        }
        Ok(())
    }

    /// One bit of an integer, with Read Modify Write: the mask is the
    /// integer's size, read first if this session has not read it.
    async fn write_bit(&mut self, tag: &TagPath, bit: u8, on: bool) -> Result<(), Error> {
        let ty = match self.known.get(tag.segments()) {
            Some((ty, _)) => *ty,
            None => self.read_elements(tag, 1).await?.0,
        };
        let size = match ty.size() {
            Some(size) if ty.has_bits() => size,
            _ => {
                return Err(Error::Invalid(format!(
                    "{tag}: a {ty} has no bits to write one at a time"
                )))
            }
        };
        if usize::from(bit) >= size * 8 {
            return Err(Error::Invalid(format!("{tag}: a {ty} has no bit {bit}")));
        }
        let mut or = vec![0u8; size];
        let mut and = vec![0xFFu8; size];
        let (byte, mask) = (usize::from(bit / 8), 1u8 << (bit % 8));
        if on {
            or[byte] |= mask;
        } else {
            and[byte] &= !mask;
        }
        let mut ask = (size as u16).to_le_bytes().to_vec();
        ask.extend_from_slice(&or);
        ask.extend_from_slice(&and);
        let reply = self
            .call(&cip::request(
                service::READ_MODIFY_WRITE,
                tag.segments(),
                &ask,
            ))
            .await?;
        Reply::to(&reply, service::READ_MODIFY_WRITE)?.ok()?;
        Ok(())
    }

    /// Close the CIP connection and the session. The device would close
    /// them itself in time, so a failure here is not reported.
    pub async fn close(mut self) {
        if !self.broken {
            self.close_connection().await;
            let _ = self.send(command::UNREGISTER_SESSION, &[]).await;
        }
        let _ = self.stream.shutdown().await;
    }

    /// One request and its reply, both CIP messages, with the session
    /// marked broken when the link fails.
    pub(crate) async fn call(&mut self, message: &[u8]) -> Result<Vec<u8>, Error> {
        if self.broken {
            return Err(Error::Closed);
        }
        if matches!(self.link, Link::Connected(_)) && self.used.elapsed() > KEEP {
            self.reopen().await?;
        }
        let result = within(self.timeout, self.exchange(message)).await;
        self.settle(&result);
        result
    }

    fn settle<T>(&mut self, result: &Result<T, Error>) {
        if result.as_ref().is_err_and(Error::is_link) {
            self.broken = true;
        }
        self.used = Instant::now();
    }

    async fn exchange(&mut self, message: &[u8]) -> Result<Vec<u8>, Error> {
        let connected = match &mut self.link {
            Link::Connected(c) => {
                c.seq = c.seq.wrapping_add(1);
                Some((c.seq, c.o_t, c.ids.t_o))
            }
            Link::Unconnected => None,
        };
        let Some((seq, o_t, t_o)) = connected else {
            return self.unconnected(message, true).await;
        };
        let mut data = seq.to_le_bytes().to_vec();
        data.extend_from_slice(message);
        let packet = encap::packet(
            0,
            &[
                (item::CONNECTED_ADDRESS, &o_t.to_le_bytes()),
                (item::CONNECTED_DATA, &data),
            ],
        );
        self.send(command::SEND_UNIT_DATA, &packet).await?;
        let (_, reply) = self.receive(command::SEND_UNIT_DATA).await?;
        let items = encap::items(&reply).map_err(Error::Protocol)?;
        if encap::find(&items, item::CONNECTED_ADDRESS) != Some(&t_o.to_le_bytes()[..]) {
            return Err(Error::Protocol("a reply on another connection".into()));
        }
        let data = encap::find(&items, item::CONNECTED_DATA)
            .filter(|d| d.len() >= 2)
            .ok_or_else(|| Error::Protocol("a connected reply with no data".into()))?;
        if data[..2] != seq.to_le_bytes() {
            return Err(Error::Protocol("a reply to another request".into()));
        }
        Ok(data[2..].to_vec())
    }

    /// An unconnected request: through the route by Unconnected Send when
    /// `routed`, to the device's own objects otherwise.
    async fn unconnected(&mut self, message: &[u8], routed: bool) -> Result<Vec<u8>, Error> {
        let wrapped;
        let message = if routed && !self.route.is_direct() {
            wrapped = cip::unconnected_send(message, self.route.segments(), self.timeout);
            &wrapped[..]
        } else {
            message
        };
        let packet = encap::packet(
            0,
            &[(item::NULL_ADDRESS, &[]), (item::UNCONNECTED_DATA, message)],
        );
        let context = self.send(command::SEND_RR_DATA, &packet).await?;
        let (head, reply) = self.receive(command::SEND_RR_DATA).await?;
        if head.context != context {
            return Err(Error::Protocol("a reply to another request".into()));
        }
        let items = encap::items(&reply).map_err(Error::Protocol)?;
        encap::find(&items, item::UNCONNECTED_DATA)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| Error::Protocol("a reply with no data".into()))
    }

    async fn send(&mut self, command: u16, data: &[u8]) -> Result<u64, Error> {
        self.context = self.context.wrapping_add(1);
        let bytes = encap::frame(command, self.session, 0, self.context, data);
        self.stream.write_all(&bytes).await?;
        Ok(self.context)
    }

    async fn receive(&mut self, command: u16) -> Result<(encap::Header, Vec<u8>), Error> {
        let (head, data) = encap::read(&mut self.stream).await?.ok_or_else(|| {
            Error::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the device closed the connection",
            ))
        })?;
        if head.command != command {
            return Err(Error::Protocol(format!(
                "command 0x{:04X} where 0x{command:04X} was due",
                head.command
            )));
        }
        if head.status != 0 {
            return Err(Error::Session(head.status));
        }
        if command != command::REGISTER_SESSION && head.session != self.session {
            return Err(Error::Protocol("a reply in another session".into()));
        }
        Ok((head, data))
    }

    async fn register(&mut self) -> Result<(), Error> {
        self.send(command::REGISTER_SESSION, &[1, 0, 0, 0]).await?;
        let (head, _) = self.receive(command::REGISTER_SESSION).await?;
        if head.session == 0 {
            return Err(Error::Protocol("the device gave a session of 0".into()));
        }
        self.session = head.session;
        Ok(())
    }

    /// The connection path: the route, then the controller's Message
    /// Router.
    fn connection_path(&self) -> Vec<u8> {
        let mut path = self.route.segments().to_vec();
        path.extend_from_slice(&cip::MESSAGE_ROUTER);
        path
    }

    /// A connection as large as the controller takes, or none when it
    /// takes none or has none free.
    async fn open_connection(&mut self) -> Result<Link, Error> {
        let path = self.connection_path();
        for large in [true, false] {
            let ids = Ids::new();
            let size = if large { LARGE } else { SMALL };
            let code = if large {
                service::LARGE_FORWARD_OPEN
            } else {
                service::FORWARD_OPEN
            };
            let message = connection::open(large, size, &ids, &path, self.timeout);
            let result = within(self.timeout, self.unconnected(&message, false)).await;
            self.settle(&result);
            let reply = result?;
            let reply = Reply::to(&reply, code)?;
            let status = reply.status;
            if status.is_ok() {
                let o_t = connection::opened(reply.data, &ids)?;
                return Ok(Link::Connected(Connection {
                    ids,
                    o_t,
                    seq: 0,
                    large,
                }));
            }
            let unsupported = status.general == Status::SERVICE_NOT_SUPPORTED;
            if large && (unsupported || status.ext() == Some(Status::INVALID_CONNECTION_SIZE)) {
                continue;
            }
            let none_free = matches!(
                status.ext(),
                Some(Status::OUT_OF_CONNECTIONS | Status::TARGET_OUT_OF_CONNECTIONS)
            );
            if unsupported || (none_free && status.general == Status::CONNECTION_FAILURE) {
                return Ok(Link::Unconnected);
            }
            return Err(Error::Refused(status));
        }
        Ok(Link::Unconnected)
    }

    async fn close_connection(&mut self) {
        if let Link::Connected(c) = std::mem::replace(&mut self.link, Link::Unconnected) {
            let message = connection::close(&c.ids, &self.connection_path(), self.timeout);
            let result = within(self.timeout, self.unconnected(&message, false)).await;
            self.settle(&result);
        }
    }

    /// A connection idle past the controller's patience, opened again.
    async fn reopen(&mut self) -> Result<(), Error> {
        self.close_connection().await;
        if self.broken {
            return Err(Error::Closed);
        }
        match self.open_connection().await {
            Ok(link) => {
                self.link = link;
                Ok(())
            }
            Err(e) => {
                self.broken = true;
                Err(e)
            }
        }
    }

    async fn read_identity(&mut self) -> Result<Option<Identity>, Error> {
        let reply = self
            .call(&cip::request(
                service::GET_ATTRIBUTES_ALL,
                &cip::IDENTITY,
                &[],
            ))
            .await?;
        let reply = Reply::to(&reply, service::GET_ATTRIBUTES_ALL)?;
        if reply.status.is_ok() {
            Ok(Identity::parse(reply.data))
        } else if reply.status.general == Status::CONNECTION_FAILURE {
            Err(Error::Rejected(reply.status))
        } else {
            Ok(None)
        }
    }
}

/// Whether more of a read is to come: the status of a reply that carries
/// data.
fn more(status: &Status) -> Result<bool, Error> {
    match status.general {
        Status::SUCCESS => Ok(false),
        Status::PARTIAL_TRANSFER => Ok(true),
        _ => Err(Error::Rejected(status.clone())),
    }
}

/// The value a read of `tag` gave: the bit it names, if it names one.
pub(crate) fn finish(tag: &TagPath, ty: Type, data: &[u8]) -> Result<Value, Error> {
    let value = Value::decode(ty, data).map_err(Error::Invalid)?;
    match tag.bit() {
        None => Ok(value),
        Some(n) => value
            .bit(n)
            .map(Value::Bool)
            .ok_or_else(|| Error::Invalid(format!("{tag}: a {ty} has no bit {n}"))),
    }
}

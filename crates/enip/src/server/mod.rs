//! A small Logix controller in memory, for tests and simulators.
//!
//! It answers as a CompactLogix or ControlLogix does over EtherNet/IP:
//! sessions; connections by Large Forward Open or Forward Open;
//! unconnected messages through the backplane to its slot; Read Tag, Read
//! Tag Fragmented, Write Tag, Write Tag Fragmented and Read Modify Write;
//! Multiple Service Packet; its identity, tag list and structure
//! templates. It can also play one without Large Forward Open, one that
//! takes no connections, one without Multiple Service Packet, or a
//! Micro800, which takes no route.
//!
//! ```no_run
//! # async fn run() -> std::io::Result<()> {
//! use enip::server::{Controller, Server, Udt};
//! use enip::{Type, Value};
//!
//! let plc = Controller::new();
//! plc.add("Speed", Value::Real(0.0)).unwrap();
//! plc.add_string("Recipe", "Line 1").unwrap();
//! let motor = Udt::new("Motor").member("Amps", Type::Real).member("Running", Type::Bool);
//! plc.add_udt("Pump", &motor).unwrap();
//! let server = Server::bind("127.0.0.1:44818", plc.clone()).await?;
//! tokio::spawn(server.run());
//! plc.set("Pump.Amps", Value::Real(3.5)).unwrap();
//! # Ok(())
//! # }
//! ```

mod services;
mod tags;

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};

use crate::cip::{self, service, CONNECTION_MANAGER, MESSAGE_ROUTER};
use crate::client::Identity;
use crate::connection::{self, Ids, LARGE, SMALL};
use crate::data::{Type, Value, STRING_HANDLE, STRING_SIZE};
use crate::encap::{self, command, item};
use crate::error::Status;
use crate::path::TagPath;
use tags::{segments, Place, State, Tag, Ty};

/// Connections one session may hold open.
const MOST_CONNECTIONS: usize = 8;

/// A structure type (a UDT) to make tags of: its members, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Udt {
    name: String,
    members: Vec<(String, Part)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Bool,
    Atomic(Type),
    Array(Type, u32),
    Text(usize),
    Struct(Udt),
}

impl Udt {
    pub fn new(name: &str) -> Udt {
        Udt {
            name: name.to_string(),
            members: Vec::new(),
        }
    }

    /// A member of an atomic type. BOOLs are packed eight to a hidden
    /// byte, as Logix packs them.
    pub fn member(mut self, name: &str, ty: Type) -> Udt {
        let part = if ty == Type::Bool {
            Part::Bool
        } else {
            Part::Atomic(ty)
        };
        self.members.push((name.to_string(), part));
        self
    }

    /// An array member of `len` elements of an atomic type.
    pub fn array(mut self, name: &str, ty: Type, len: u32) -> Udt {
        self.members.push((name.to_string(), Part::Array(ty, len)));
        self
    }

    /// A string member holding `capacity` characters: 82 is Logix's
    /// STRING.
    pub fn string(mut self, name: &str, capacity: usize) -> Udt {
        self.members.push((name.to_string(), Part::Text(capacity)));
        self
    }

    /// A member that is itself a structure.
    pub fn udt(mut self, name: &str, udt: &Udt) -> Udt {
        self.members
            .push((name.to_string(), Part::Struct(udt.clone())));
        self
    }

    fn check(&self) -> Result<(), String> {
        for (name, part) in &self.members {
            TagPath::parse(name).map_err(|e| e.to_string())?;
            match part {
                Part::Atomic(t) if t.size().is_none() => {
                    return Err(format!("{}.{name}: a member is of an atomic type", self.name))
                }
                Part::Array(t, n) if t.size().is_none() || *t == Type::Bool || *n == 0 => {
                    return Err(format!(
                        "{}.{name}: an array member is of an atomic type other than BOOL, with elements",
                        self.name
                    ))
                }
                Part::Struct(inner) => inner.check()?,
                _ => {}
            }
        }
        Ok(())
    }
}

/// A Logix controller's tags and identity, shared by its connections and
/// whoever holds a clone, to set inputs or look at what was written.
#[derive(Clone)]
pub struct Controller(Arc<Mutex<State>>);

impl Default for Controller {
    fn default() -> Controller {
        Controller::new()
    }
}

impl Controller {
    /// No tags, and an identity of `enip test controller`.
    pub fn new() -> Controller {
        Controller(Arc::new(Mutex::new(State {
            tags: Vec::new(),
            layouts: Vec::new(),
            identity: Identity {
                vendor: 1,
                device_type: 0x0E,
                product_code: 0x00A6,
                revision: (33, 11),
                status: 0x0060,
                serial: 0x0C1A_5000,
                product_name: "enip test controller".into(),
            },
        })))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn identity(&self) -> Identity {
        self.lock().identity.clone()
    }

    pub fn set_product_name(&self, name: &str) {
        self.lock().identity.product_name = name.to_string();
    }

    fn insert(
        &self,
        name: &str,
        make: impl FnOnce(&mut State) -> Result<Tag, String>,
    ) -> Result<(), String> {
        let path = TagPath::parse(name).map_err(|e| e.to_string())?;
        let parts = segments(path.segments()).unwrap_or_default();
        let program = name.len() > 8 && name[..8].eq_ignore_ascii_case("program:");
        if path.bit().is_some() || parts.len() != 1 + usize::from(program) || name.contains('[') {
            return Err(format!(
                "`{name}` is not a tag's name: it names a part of one"
            ));
        }
        let mut state = self.lock();
        if state.find(name).is_some() {
            return Err(format!("the controller has a tag `{name}` already"));
        }
        let mut tag = make(&mut state)?;
        tag.name = name.to_string();
        state.tags.push(tag);
        Ok(())
    }

    /// A tag holding `value`, of its type: an atomic one, or a STRING
    /// made with [`Value::string`]. Add a program's tag as
    /// `Program:Name.Tag`.
    pub fn add(&self, name: &str, value: Value) -> Result<(), String> {
        self.insert(name, |state| {
            let (_, data) = value.encode();
            let ty = match value {
                Value::Struct {
                    handle: STRING_HANDLE,
                    ref data,
                } if data.len() == STRING_SIZE => Ty::Struct(state.string_layout(STRING_SIZE - 6)),
                Value::Struct { .. } => {
                    return Err(
                        "a structure is added with add_udt, a STRING with add_string".into(),
                    )
                }
                ref atomic => Ty::Atomic(atomic.ty()),
            };
            Ok(Tag {
                name: String::new(),
                ty,
                dims: Vec::new(),
                data,
                read_only: false,
            })
        })
    }

    /// A STRING tag holding `text`.
    pub fn add_string(&self, name: &str, text: &str) -> Result<(), String> {
        self.add(name, Value::string(STRING_HANDLE, STRING_SIZE, text)?)
    }

    /// An array of an atomic type, of up to three dimensions, of zeros.
    pub fn add_array(&self, name: &str, ty: Type, dims: &[u32]) -> Result<(), String> {
        if ty.size().is_none() || ty == Type::Bool {
            return Err(format!("an array of {ty} is not one this controller holds"));
        }
        if dims.is_empty() || dims.len() > 3 || dims.contains(&0) {
            return Err("an array has one to three dimensions, none of them 0".into());
        }
        let len: usize =
            dims.iter().map(|d| *d as usize).product::<usize>() * ty.size().unwrap_or(0);
        self.insert(name, |_| {
            Ok(Tag {
                name: String::new(),
                ty: Ty::Atomic(ty),
                dims: dims.to_vec(),
                data: vec![0; len],
                read_only: false,
            })
        })
    }

    /// A tag of the structure `udt`, of zeros.
    pub fn add_udt(&self, name: &str, udt: &Udt) -> Result<(), String> {
        udt.check()?;
        self.insert(name, |state| {
            let id = state.udt_layout(udt);
            let size = state.size_of(Ty::Struct(id));
            Ok(Tag {
                name: String::new(),
                ty: Ty::Struct(id),
                dims: Vec::new(),
                data: vec![0; size],
                read_only: false,
            })
        })
    }

    /// Make a tag's External Access read only: a write to it is refused.
    pub fn read_only(&self, name: &str) -> Result<(), String> {
        let mut state = self.lock();
        let i = state.find(name).ok_or_else(|| format!("no tag `{name}`"))?;
        state.tags[i].read_only = true;
        Ok(())
    }

    fn place(state: &State, path: &TagPath) -> Result<Place, String> {
        let segs = segments(path.segments()).ok_or("not a path")?;
        state.resolve(&segs).map_err(|s| s.to_string())
    }

    /// The value `path` names, as a client would read it: `Speed`,
    /// `Pump.Amps`, `Grid[1,2]`, `Flags.3`.
    pub fn get(&self, path: &str) -> Option<Value> {
        let path = TagPath::parse(path).ok()?;
        let state = self.lock();
        let value = state.value(&Controller::place(&state, &path).ok()?)?;
        match path.bit() {
            Some(n) => value.bit(n).map(Value::Bool),
            None => Some(value),
        }
    }

    /// Set what `path` names, read only or not. `value` must be of its
    /// type; a bit of an integer takes a BOOL.
    pub fn set(&self, path: &str, value: Value) -> Result<(), String> {
        let path = TagPath::parse(path).map_err(|e| e.to_string())?;
        let mut state = self.lock();
        let place = Controller::place(&state, &path)?;
        let have = state.value(&place).ok_or("nothing to set there")?;
        if let Some(n) = path.bit() {
            let (Value::Bool(on), Some(_)) = (&value, have.bit(n)) else {
                return Err(format!("{path}: a bit takes a BOOL, of an integer"));
            };
            let byte = Place {
                offset: place.offset + usize::from(n / 8),
                bit: Some(n % 8),
                ..place
            };
            state.put(&byte, 0, &[u8::from(*on)]);
            return Ok(());
        }
        if have.ty() != value.ty() {
            return Err(format!(
                "{path} holds a {}, not a {}",
                have.ty(),
                value.ty()
            ));
        }
        let (_, data) = value.encode();
        if place.bit.is_none() && data.len() != place.elem {
            return Err(format!(
                "{path} holds {} bytes, not {}",
                place.elem,
                data.len()
            ));
        }
        state.put(&place, 0, &data);
        Ok(())
    }

    /// Set the string `path` names to `text`.
    pub fn set_string(&self, path: &str, text: &str) -> Result<(), String> {
        let Some(Value::Struct { handle, data }) = self.get(path) else {
            return Err(format!("{path} is not a string"));
        };
        self.set(path, Value::string(handle, data.len(), text)?)
    }

    fn answer(&self, message: &[u8], limit: usize, batches: bool) -> Vec<u8> {
        services::answer(&mut self.lock(), message, limit, batches)
    }
}

/// How the device behaves.
#[derive(Clone, Copy, Debug)]
struct Conduct {
    /// The slot it is in, or `None` when it answers itself, as a
    /// Micro800 does.
    slot: Option<u8>,
    large: bool,
    connections: bool,
    batches: bool,
}

/// The device on the network: an EtherNet/IP listener in front of a
/// [`Controller`].
pub struct Server {
    listener: TcpListener,
    controller: Controller,
    conduct: Conduct,
}

impl Server {
    /// Listen at `addr`, as a controller in slot 0 (a CompactLogix).
    pub async fn bind(addr: impl ToSocketAddrs, controller: Controller) -> io::Result<Server> {
        Ok(Server {
            listener: TcpListener::bind(addr).await?,
            controller,
            conduct: Conduct {
                slot: Some(0),
                large: true,
                connections: true,
                batches: true,
            },
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Be the controller in `slot` of a chassis.
    pub fn slot(mut self, slot: u8) -> Server {
        self.conduct.slot = Some(slot);
        self
    }

    /// Answer requests itself, with no route, as a Micro800 does.
    pub fn direct(mut self) -> Server {
        self.conduct.slot = None;
        self
    }

    /// Refuse Large Forward Open, as older controllers do.
    pub fn without_large_forward_open(mut self) -> Server {
        self.conduct.large = false;
        self
    }

    /// Take no connections: unconnected messages only.
    pub fn without_connections(mut self) -> Server {
        self.conduct.connections = false;
        self
    }

    /// Refuse Multiple Service Packet.
    pub fn without_batches(mut self) -> Server {
        self.conduct.batches = false;
        self
    }

    /// Answer clients until the task is dropped, which drops their
    /// sessions too, as a controller that goes away does.
    pub async fn run(self) {
        let mut sessions = tokio::task::JoinSet::new();
        loop {
            let Ok((stream, _)) = self.listener.accept().await else {
                continue;
            };
            while sessions.try_join_next().is_some() {}
            let _ = stream.set_nodelay(true);
            let session = Session {
                controller: self.controller.clone(),
                conduct: self.conduct,
                open: Vec::new(),
            };
            sessions.spawn(session.serve(stream));
        }
    }
}

struct Open {
    o_t: u32,
    ids: Ids,
    size: usize,
}

struct Session {
    controller: Controller,
    conduct: Conduct,
    open: Vec<Open>,
}

static NEXT: AtomicU32 = AtomicU32::new(0x0001_0000);

impl Session {
    async fn serve(mut self, mut stream: TcpStream) -> io::Result<()> {
        let mut session = 0;
        while let Some((head, data)) = encap::read(&mut stream).await? {
            let reply = |status: u32, body: &[u8]| {
                encap::frame(head.command, head.session, status, head.context, body)
            };
            let out = match head.command {
                command::REGISTER_SESSION => {
                    session = NEXT.fetch_add(1, Ordering::Relaxed);
                    encap::frame(head.command, session, 0, head.context, &data)
                }
                command::UNREGISTER_SESSION => return Ok(()),
                command::SEND_RR_DATA | command::SEND_UNIT_DATA
                    if session == 0 || head.session != session =>
                {
                    reply(0x0064, &[])
                }
                command::SEND_RR_DATA => {
                    let items = encap::items(&data).unwrap_or_default();
                    match encap::find(&items, item::UNCONNECTED_DATA) {
                        Some(message) => {
                            let answer = self.unconnected(message);
                            reply(
                                0,
                                &encap::packet(
                                    0,
                                    &[(item::NULL_ADDRESS, &[]), (item::UNCONNECTED_DATA, &answer)],
                                ),
                            )
                        }
                        None => reply(0x0003, &[]),
                    }
                }
                command::SEND_UNIT_DATA => {
                    let items = encap::items(&data).unwrap_or_default();
                    let to = encap::find(&items, item::CONNECTED_ADDRESS)
                        .and_then(|b| Some(u32::from_le_bytes(b.try_into().ok()?)));
                    let body = encap::find(&items, item::CONNECTED_DATA).filter(|b| b.len() >= 2);
                    let open = to.and_then(|to| self.open.iter().find(|o| o.o_t == to));
                    // Data on a connection it does not have is dropped, as a
                    // controller drops it.
                    let (Some(open), Some(body)) = (open, body) else {
                        continue;
                    };
                    let answer =
                        self.controller
                            .answer(&body[2..], open.size, self.conduct.batches);
                    let mut back = body[..2].to_vec();
                    back.extend_from_slice(&answer);
                    let t_o = open.ids.t_o.to_le_bytes();
                    reply(
                        0,
                        &encap::packet(
                            0,
                            &[
                                (item::CONNECTED_ADDRESS, &t_o),
                                (item::CONNECTED_DATA, &back),
                            ],
                        ),
                    )
                }
                _ => reply(0x0001, &[]),
            };
            stream.write_all(&out).await?;
        }
        Ok(())
    }

    fn route(&self) -> Vec<u8> {
        self.conduct
            .slot
            .map_or_else(Vec::new, |slot| vec![0x01, slot])
    }

    fn unconnected(&mut self, message: &[u8]) -> Vec<u8> {
        let Some((code, path, data)) = services::split(message) else {
            return cip::reply(0, &Status::new(Status::NOT_ENOUGH_DATA), &[]);
        };
        let refuse = |status: Status| cip::reply(code, &status, &[]);
        if path == CONNECTION_MANAGER {
            return match code {
                service::FORWARD_OPEN => self.forward_open(false, data),
                service::LARGE_FORWARD_OPEN => self.forward_open(true, data),
                service::FORWARD_CLOSE => self.forward_close(data),
                service::UNCONNECTED_SEND => self.unconnected_send(data),
                _ => refuse(Status::new(Status::SERVICE_NOT_SUPPORTED)),
            };
        }
        if self.conduct.slot.is_none() || path == cip::IDENTITY {
            self.controller
                .answer(message, usize::from(SMALL), self.conduct.batches)
        } else {
            // A communications module holds no tags: they are behind it.
            refuse(Status::new(Status::PATH_DESTINATION_UNKNOWN))
        }
    }

    fn forward_open(&mut self, large: bool, data: &[u8]) -> Vec<u8> {
        let code = if large {
            service::LARGE_FORWARD_OPEN
        } else {
            service::FORWARD_OPEN
        };
        let refuse = |status: Status| cip::reply(code, &status, &[]);
        if !self.conduct.connections || large && !self.conduct.large {
            return refuse(Status::new(Status::SERVICE_NOT_SUPPORTED));
        }
        let Some(opening) = connection::opening(large, data) else {
            return refuse(Status::new(Status::NOT_ENOUGH_DATA));
        };
        let mut path = self.route();
        path.extend_from_slice(&MESSAGE_ROUTER);
        if opening.path != path {
            return refuse(Status::with(
                Status::CONNECTION_FAILURE,
                Status::LINK_ADDRESS_NOT_VALID,
            ));
        }
        if self.open.len() >= MOST_CONNECTIONS {
            return refuse(Status::with(
                Status::CONNECTION_FAILURE,
                Status::OUT_OF_CONNECTIONS,
            ));
        }
        let most = if large { LARGE } else { SMALL };
        if opening.size > most || opening.size < 64 {
            return refuse(Status::with(
                Status::CONNECTION_FAILURE,
                Status::INVALID_CONNECTION_SIZE,
            ));
        }
        let o_t = NEXT.fetch_add(1, Ordering::Relaxed);
        let accepted = connection::accepted(o_t, &opening.ids);
        self.open.push(Open {
            o_t,
            ids: opening.ids,
            size: usize::from(opening.size),
        });
        cip::reply(code, &Status::default(), &accepted)
    }

    fn forward_close(&mut self, data: &[u8]) -> Vec<u8> {
        let code = service::FORWARD_CLOSE;
        let fields = (
            data.get(2..4).map(|b| u16::from_le_bytes([b[0], b[1]])),
            data.get(6..10)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        );
        let (Some(serial), Some(originator)) = fields else {
            return cip::reply(code, &Status::new(Status::NOT_ENOUGH_DATA), &[]);
        };
        match self
            .open
            .iter()
            .position(|o| o.ids.serial == serial && o.ids.originator == originator)
        {
            Some(i) => {
                self.open.remove(i);
                let mut back = data[2..10].to_vec();
                back.extend_from_slice(&[0, 0]);
                cip::reply(code, &Status::default(), &back)
            }
            None => cip::reply(
                code,
                &Status::with(Status::CONNECTION_FAILURE, Status::CONNECTION_NOT_FOUND),
                &[],
            ),
        }
    }

    fn unconnected_send(&mut self, data: &[u8]) -> Vec<u8> {
        let code = service::UNCONNECTED_SEND;
        let size = data
            .get(2..4)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
        let message = size.and_then(|n| data.get(4..4 + n));
        let at = 4 + size.unwrap_or(0) + size.unwrap_or(0) % 2;
        let words = data.get(at).map(|w| 2 * usize::from(*w));
        let route = words.and_then(|n| data.get(at + 2..at + 2 + n));
        let (Some(message), Some(route)) = (message, route) else {
            return cip::reply(code, &Status::new(Status::NOT_ENOUGH_DATA), &[]);
        };
        if self.conduct.slot.is_none() || route != self.route() {
            return cip::reply(
                code,
                &Status::with(Status::CONNECTION_FAILURE, Status::LINK_ADDRESS_NOT_VALID),
                &[0],
            );
        }
        self.controller
            .answer(message, usize::from(SMALL), self.conduct.batches)
    }
}

//! One connection to each PLC for the whole process.
//!
//! TwinCAT takes one ADS connection from a computer: a second, from the
//! same address, closes the first. So every gateway to a PLC shares one
//! [`Link`]: a thread that holds the `ads` client, whose calls block, and
//! runs each gateway's requests in turn.
//!
//! Before the client connects, a probe of our own asks the PLC's state,
//! so a port that is not an AMS router, or a PLC with no route for this
//! computer, is said plainly (the client would take a stranger's first
//! bytes as a packet length and wait for that many). A panic in the
//! client, on something the PLC sent, is caught and taken as a lost
//! connection.
//!
//! Each client's notifications go to the gateways through a
//! [`Registry`](super::notify::Registry). A new client is a new
//! generation: notifications added on the one before are gone, and the
//! gateways add theirs again when they see the generation change.

use ads::{AmsAddr, AmsNetId, Client, Device, Timeouts};
use std::any::Any;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::oneshot;

use super::notify::{self, Registry, Subscriber, Wanted};
use crate::driver::DriverError;

/// The AMS port this computer's requests come from.
const SOURCE_PORT: u16 = 58913;

/// The longest reply the probe takes as an AMS packet.
const MOST_PROBE: u32 = 1 << 16;

/// AMS commands and flags the probe sends.
const READ_STATE: u16 = 4;
const REQUEST: u16 = 4;

type Job = Box<dyn FnOnce(&mut Conn) + Send>;

/// Notifications added: each a handle or why not, or why none were, and
/// the client's generation.
pub(super) type Subscribed = (Result<Vec<Result<u32, String>>, String>, u64);

/// The connection to one PLC, shared by every gateway to it here.
#[derive(Clone)]
pub(super) struct Link {
    shared: Arc<Shared>,
}

struct Shared {
    jobs: mpsc::Sender<Job>,
    source: Option<AmsNetId>,
    /// Which client the worker has: one more each time it connects.
    generation: Arc<AtomicU64>,
}

fn links() -> &'static Mutex<HashMap<SocketAddr, Weak<Shared>>> {
    static LINKS: OnceLock<Mutex<HashMap<SocketAddr, Weak<Shared>>>> = OnceLock::new();
    LINKS.get_or_init(Default::default)
}

fn shown(id: Option<AmsNetId>) -> String {
    id.map_or_else(|| "this computer's own NetId".into(), |id| id.to_string())
}

impl Link {
    /// The link to the PLC at `addr`, as this computer's NetId `source`
    /// (its address with `.1.1` when none): the one already open, or a
    /// new one. Refused when one is open with another NetId, which the
    /// PLC could not take at once.
    pub fn open(
        addr: SocketAddr,
        source: Option<AmsNetId>,
        timeout: Duration,
    ) -> Result<Link, String> {
        let mut links = links().lock().unwrap_or_else(|e| e.into_inner());
        links.retain(|_, link| link.strong_count() > 0);
        if let Some(shared) = links.get(&addr).and_then(Weak::upgrade) {
            if shared.source != source {
                return Err(format!(
                    "another ADS gateway here reaches {addr} as {}: TwinCAT takes one \
                     connection from a computer, so give every gateway to it the same ams_net_id",
                    shown(shared.source)
                ));
            }
            return Ok(Link { shared });
        }
        let (jobs, inbox) = mpsc::channel::<Job>();
        let generation = Arc::new(AtomicU64::new(0));
        let conn = Conn {
            addr,
            source,
            timeout,
            client: None,
            asked: None,
            registry: Registry::default(),
            generation: Arc::clone(&generation),
            orphans: Vec::new(),
        };
        std::thread::Builder::new()
            .name(format!("ads {addr}"))
            .spawn(move || {
                // Until the last gateway lets go.
                let mut conn = conn;
                while let Ok(job) = inbox.recv() {
                    job(&mut conn);
                }
            })
            .map_err(|e| format!("starting the ADS thread: {e}"))?;
        let shared = Arc::new(Shared {
            jobs,
            source,
            generation,
        });
        links.insert(addr, Arc::downgrade(&shared));
        Ok(Link { shared })
    }

    /// Run `f` with the runtime at AMS port `port` of the PLC `target`
    /// (the PLC's own NetId when none), connecting first if need be.
    pub async fn call<T, F>(
        &self,
        target: Option<AmsNetId>,
        port: u16,
        f: F,
    ) -> Result<T, DriverError>
    where
        T: Send + 'static,
        F: for<'c> FnOnce(Device<'c>) -> ads::Result<T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |conn: &mut Conn| {
            let _ = tx.send(conn.run(target, port, f));
        });
        self.send(job, rx).await?
    }

    async fn send<T>(&self, job: Job, rx: oneshot::Receiver<T>) -> Result<T, DriverError> {
        let stopped = || DriverError::Link("the ADS thread stopped".into());
        self.shared.jobs.send(job).map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())
    }

    /// The client the worker has now: notifications added on another are
    /// gone.
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    /// Add notifications for `wanted` on runtime `port` of `target`, their
    /// samples to go to `to`.
    pub async fn subscribe(
        &self,
        target: Option<AmsNetId>,
        port: u16,
        wanted: Vec<Wanted>,
        to: Subscriber,
    ) -> Result<Subscribed, DriverError> {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |conn: &mut Conn| {
            let _ = tx.send(conn.subscribe(target, port, &wanted, &to));
        });
        self.send(job, rx).await?
    }

    /// Delete `handles`, added at `generation`, if that client is still
    /// the one: with another, they went with the one before.
    pub async fn unsubscribe(
        &self,
        target: Option<AmsNetId>,
        port: u16,
        handles: Vec<u32>,
        generation: u64,
    ) {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |conn: &mut Conn| {
            // A newer connection's handles may have the same numbers.
            if conn.generation.load(Ordering::SeqCst) == generation {
                let added = conn.registry.forget(&handles);
                if conn.client.is_some() && !conn.registry.closed() && !added.is_empty() {
                    let _ = conn.run(target, port, |device| notify::delete(device, &added));
                }
            }
            let _ = tx.send(());
        });
        let _ = self.send(job, rx).await;
    }
}

/// The worker's side: the client, made when needed.
struct Conn {
    addr: SocketAddr,
    source: Option<AmsNetId>,
    timeout: Duration,
    client: Option<Client>,
    /// The PLC's NetId as it said over UDP, once asked: None when it did
    /// not answer.
    asked: Option<Option<AmsNetId>>,
    /// The client's notifications, by handle.
    registry: Registry,
    generation: Arc<AtomicU64>,
    /// Notifications of a client that went, to delete on the next: the PLC
    /// may keep them while it has not seen the connection close.
    orphans: Vec<(AmsAddr, Vec<notify::Added>)>,
}

impl Conn {
    fn run<T>(
        &mut self,
        target: Option<AmsNetId>,
        port: u16,
        f: impl for<'c> FnOnce(Device<'c>) -> ads::Result<T>,
    ) -> Result<T, DriverError> {
        let target = self.target(target)?;
        if self.client.is_some() && self.registry.closed() {
            // Its reader saw the connection close.
            self.lose_client();
        }
        if self.client.is_none() {
            self.connect(target, port)?;
        }
        let Some(client) = self.client.as_ref() else {
            return Err(DriverError::Link("not connected".into()));
        };
        let device = client.device(AmsAddr::new(target, port));
        match catch_unwind(AssertUnwindSafe(move || f(device))) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => Err(self.failed(e, target, port)),
            Err(panic) => {
                self.lose_client();
                Err(DriverError::Link(format!(
                    "the ADS client failed on what the PLC sent: {}",
                    panic_text(&panic)
                )))
            }
        }
    }

    /// A router on this computer, which gives a client its address rather
    /// than taking a route for it.
    fn local(&self) -> bool {
        self.addr.ip().is_loopback() && self.source.is_none()
    }

    /// The PLC's NetId: as given; this computer's own for a router here;
    /// as the PLC says over UDP; or its address with `.1.1`, as TwinCAT
    /// names a computer unless told otherwise.
    fn target(&mut self, given: Option<AmsNetId>) -> Result<AmsNetId, DriverError> {
        if let Some(id) = given {
            return Ok(id);
        }
        if self.addr.ip().is_loopback() {
            // The client puts its own NetId for this one.
            return Ok(AmsNetId::local());
        }
        let IpAddr::V4(ip) = self.addr.ip() else {
            return Err(DriverError::Link(
                "a PLC reached over IPv6 needs its AMS NetId: give target_net_id".into(),
            ));
        };
        let asked = *self.asked.get_or_insert_with(|| {
            let host = ip.to_string();
            catch_unwind(|| ads::udp::get_netid((host.as_str(), ads::UDP_PORT)))
                .ok()
                .and_then(Result::ok)
                .filter(|id| !id.is_zero())
        });
        Ok(asked.unwrap_or_else(|| AmsNetId::from_ip(ip, 1, 1)))
    }

    fn connect(&mut self, target: AmsNetId, port: u16) -> Result<(), DriverError> {
        let local = self.local();
        let me = probe(self.addr, self.source, local, target, port, self.timeout).map_err(|e| {
            if e.code == 0x7 {
                // The PLC is not who it was: ask its NetId again.
                self.asked = None;
            }
            DriverError::Link(e.why)
        })?;
        let (addr, timeout) = (self.addr, self.timeout);
        let source = if local {
            ads::Source::Request
        } else {
            ads::Source::Addr(AmsAddr::new(me, SOURCE_PORT))
        };
        match catch_unwind(move || Client::new(addr, Timeouts::new(timeout), source)) {
            Ok(Ok(client)) => {
                tracing::debug!("ads {addr}: connected as {me}, to {target} port {port}");
                let generation = self.generation.load(Ordering::SeqCst) + 1;
                let registry = Registry::new(generation);
                if let Err(e) = registry.serve(
                    client.get_notification_channel(),
                    format!("ads {addr} notifications"),
                ) {
                    tracing::warn!("ads {addr}: no thread for notifications: {e}");
                }
                self.registry = registry;
                self.generation.store(generation, Ordering::SeqCst);
                // Notifications of the client before, if the PLC kept them.
                for (to, added) in std::mem::take(&mut self.orphans) {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        notify::delete(client.device(to), &added)
                    }));
                }
                self.client = Some(client);
                Ok(())
            }
            Ok(Err(e)) => Err(DriverError::Link(format!("connecting to {addr}: {e}"))),
            Err(panic) => Err(DriverError::Link(format!(
                "connecting to {addr}: {}",
                panic_text(&panic)
            ))),
        }
    }

    /// Let the client go, keeping its notifications' handles to delete.
    fn lose_client(&mut self) {
        self.client = None;
        self.orphans.extend(self.registry.drain());
        // Kept for the next connection only: older ones are long gone.
        if self.orphans.len() > 1 {
            self.orphans.drain(..self.orphans.len() - 1);
        }
    }

    /// Add notifications, for the first runtime on this connection to ask.
    fn subscribe(
        &mut self,
        target: Option<AmsNetId>,
        port: u16,
        wanted: &[Wanted],
        to: &Subscriber,
    ) -> Result<Subscribed, DriverError> {
        // Connected first: a new client brings a new registry.
        self.run(target, port, |_| Ok(()))?;
        let from = AmsAddr::new(self.target(target)?, port);
        if !self.registry.claim(from) {
            let why = "another runtime on this PLC has the notifications of this connection";
            return Ok((Err(why.into()), self.generation.load(Ordering::SeqCst)));
        }
        let dead = self.registry.dead();
        if !dead.is_empty() {
            self.run(target, port, |device| notify::delete(device, &dead))?;
        }
        let added = self.run(target, port, |device| notify::add(device, wanted))?;
        // A run that found the connection closed made another: these are
        // of that one, its registry new.
        let generation = self.generation.load(Ordering::SeqCst);
        self.registry.claim(from);
        let Some(added) = added else {
            let why = "the PLC takes no sum commands, which notifications need";
            return Ok((Err(why.into()), generation));
        };
        let taken = added
            .into_iter()
            .map(|result| match result {
                Ok(added) => {
                    self.registry.take(added, to);
                    Ok(added.handle)
                }
                Err(code) => Err(format!(
                    "the PLC added no notification: {} ({code:#x})",
                    ads_message(code)
                )),
            })
            .collect();
        Ok((Ok(taken), generation))
    }

    /// What a failed call means: a refusal of the request, or a
    /// connection to make again.
    fn failed(&mut self, e: ads::Error, target: AmsNetId, port: u16) -> DriverError {
        match &e {
            // The device's refusals: no such symbol, not permitted.
            ads::Error::Ads(_, _, code) if (0x700..0x740).contains(code) => {
                DriverError::Device(e.to_string())
            }
            ads::Error::Ads(_, _, code) if *code == 0x6 || *code == 0x7 => {
                if *code == 0x7 {
                    self.asked = None;
                }
                DriverError::Link(router_refusal(*code, target, port))
            }
            ads::Error::Overflow(_) => DriverError::Device(e.to_string()),
            _ => {
                self.lose_client();
                // The route was checked when connecting: not the cause now.
                let text = e.to_string().replace(" (route set?)", "");
                DriverError::Link(match e {
                    ads::Error::Io(..) => format!(
                        "the PLC stopped answering ({text}). If another ADS program on this \
                         computer connected to it, TwinCAT closed this connection for that one"
                    ),
                    _ => text,
                })
            }
        }
    }
}

/// What the PLC's router means by `code`, for one of the codes it answers
/// a request it cannot deliver with.
fn router_refusal(code: u32, target: AmsNetId, port: u16) -> String {
    match code {
        0x6 => format!(
            "the PLC has no runtime on AMS port {port}: check ams_port (851 for the first \
             TwinCAT 3 PLC, 801 for TwinCAT 2) and that the PLC is in run mode"
        ),
        0x7 => format!(
            "the PLC's router does not know {target}: give the PLC's AMS NetId as target_net_id"
        ),
        code => format!(
            "the PLC's router refused: {} ({code:#x})",
            ads_message(code)
        ),
    }
}

fn ads_message(code: u32) -> &'static str {
    ads::errors::ADS_ERRORS
        .iter()
        .find(|(c, _)| *c == code)
        .map_or("an ADS error", |(_, text)| text)
}

fn panic_text(panic: &Box<dyn Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".into())
}

/// Why the probe failed, with the router's code when it gave one.
struct Unreached {
    code: u32,
    why: String,
}

impl From<String> for Unreached {
    fn from(why: String) -> Unreached {
        Unreached { code: 0, why }
    }
}

/// Ask the PLC's state with a request of our own, so that a port that is
/// not an AMS router, or a PLC without a route for this computer, is said
/// plainly. Gives this computer's NetId toward the PLC: from the router
/// itself when it is `local`, on this computer.
fn probe(
    addr: SocketAddr,
    source: Option<AmsNetId>,
    local: bool,
    target: AmsNetId,
    port: u16,
    timeout: Duration,
) -> Result<AmsNetId, Unreached> {
    let mut socket = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("could not reach {addr}: {e}"))?;
    let _ = socket.set_read_timeout(Some(timeout));
    let _ = socket.set_write_timeout(Some(timeout));
    let here = socket.local_addr().map(|a| a.ip()).ok();
    let not_ads = || format!("{addr} does not speak ADS: give a TwinCAT PLC's address, port 48898");
    let (me, my_port) = if local {
        // The router gives a port, and says its NetId with it.
        socket
            .write_all(&[0, 0x10, 2, 0, 0, 0, 0, 0])
            .map_err(|e| format!("writing to {addr}: {e}"))?;
        let mut reply = [0u8; 14];
        read(&mut socket, &mut reply, addr)?;
        if reply[..6] != [0, 0x10, 8, 0, 0, 0] {
            return Err(not_ads().into());
        }
        let mut id = [0u8; 6];
        id.copy_from_slice(&reply[6..12]);
        (AmsNetId(id), u16::from_le_bytes([reply[12], reply[13]]))
    } else {
        let me = source.unwrap_or(match here {
            Some(IpAddr::V4(ip)) => AmsNetId::from_ip(ip, 1, 1),
            _ => AmsNetId::local(),
        });
        (me, SOURCE_PORT)
    };
    let target = if target == AmsNetId::local() {
        me
    } else {
        target
    };
    let mut packet = Vec::with_capacity(38);
    packet.extend([0, 0]);
    packet.extend(32u32.to_le_bytes());
    packet.extend(target.0);
    packet.extend(port.to_le_bytes());
    packet.extend(me.0);
    packet.extend(my_port.to_le_bytes());
    packet.extend(READ_STATE.to_le_bytes());
    packet.extend(REQUEST.to_le_bytes());
    packet.extend(0u32.to_le_bytes()); // no data
    packet.extend(0u32.to_le_bytes()); // no error
    packet.extend(1u32.to_le_bytes()); // invoke id
    socket
        .write_all(&packet)
        .map_err(|e| format!("writing to {addr}: {e}"))?;
    let at = here.map_or_else(|| "this computer".into(), |ip| ip.to_string());
    let mut head = [0u8; 6];
    match socket.read_exact(&mut head) {
        Ok(()) => {}
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
            ) =>
        {
            return Err(format!(
                "the PLC closed the connection: it has no route for this computer. Add a \
                 route on the PLC for AMS NetId {me} at {at}"
            )
            .into())
        }
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            return Err(format!(
                "the PLC at {addr} did not answer: check its route for AMS NetId {me} at {at}, \
                 and target_net_id ({target})"
            )
            .into())
        }
        Err(e) => return Err(format!("reading from {addr}: {e}").into()),
    }
    let length = u32::from_le_bytes([head[2], head[3], head[4], head[5]]);
    if head[..2] != [0, 0] || !(32..=MOST_PROBE).contains(&length) {
        return Err(not_ads().into());
    }
    let mut rest = vec![0u8; length as usize];
    read(&mut socket, &mut rest, addr)?;
    if local {
        // Give the port back.
        let mut close = [1, 0, 2, 0, 0, 0, 0, 0];
        close[6..].copy_from_slice(&my_port.to_le_bytes());
        let _ = socket.write_all(&close);
    }
    let word = |at: usize| u32::from_le_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]]);
    // An error in the AMS header, else the ADS result in front of the data.
    let code = match word(24) {
        0 if rest.len() >= 36 => word(32),
        code => code,
    };
    if code != 0 {
        return Err(Unreached {
            code,
            why: router_refusal(code, target, port),
        });
    }
    if rest.len() >= 38 {
        let state = u16::from_le_bytes([rest[36], rest[37]]);
        // 5 is run; a PLC in stop still answers, with its values held.
        if state != 5 {
            tracing::info!("ads {addr}: the PLC is in ADS state {state}, not run (5)");
        }
    }
    Ok(me)
}

fn read(socket: &mut TcpStream, into: &mut [u8], addr: SocketAddr) -> Result<(), String> {
    socket.read_exact(into).map_err(|e| match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => format!("{addr} did not answer"),
        _ => format!("reading from {addr}: {e}"),
    })
}

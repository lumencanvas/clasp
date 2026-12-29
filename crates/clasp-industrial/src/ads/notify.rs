//! ADS device notifications: the PLC sends a point's bytes when they
//! change, looking every poll group interval, instead of the point being
//! read.
//!
//! A symbol's notification goes by a handle for its name, as a write does,
//! so after a download it sends nothing rather than the bytes of whatever
//! is where the symbol was; the version, still read each poll, then has
//! them added again. A point by index group and offset goes by those.
//!
//! They are added and deleted with sum commands, which the `ads` client
//! does not keep track of. Those it adds itself it deletes one at a time
//! when the client goes, waiting out the timeout for each on a PLC that
//! stopped answering, while every gateway to that PLC waits. A PLC without
//! sum commands is read as before.
//!
//! One thread per connection takes the client's notifications and hands
//! each sample to the gateway whose handle it is, dropping those of a
//! handle no gateway has: the first, sent as soon as a notification is
//! added, or the last of one deleted, whose number the PLC may give a new
//! one. A point is read once its notification is added, so it misses
//! nothing for that. It also tells every gateway
//! when the connection closes, which a gateway that only listens would
//! otherwise not see until its next poll. Each runtime numbers its
//! own handles and a sample does not say which runtime sent it, so on one
//! connection the first runtime to add notifications has them: gateways
//! to the PLC's other runtimes read.

use ads::client::{WriteReadRequest, WriteRequest};
use ads::{AmsAddr, Device};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;

use super::symbols::SUM_MOST;

/// Index groups: a sum add and delete of notifications, a symbol's value,
/// handle and release by handle.
const ADD_MANY: u32 = 0xF085;
const DELETE_MANY: u32 = 0xF086;
const BY_HANDLE: u32 = 0xF005;
const HANDLE: u32 = 0xF003;
const RELEASE: u32 = 0xF006;

/// ADSTRANS_SERVERONCHA: sent when the bytes change.
const ON_CHANGE: u32 = 4;

/// A notification's bytes, for the gateway that added it.
#[derive(Debug)]
pub(super) struct Sample {
    pub handle: u32,
    pub data: Vec<u8>,
}

/// What a gateway hears of its notifications.
#[derive(Debug)]
pub(super) enum Heard {
    Sample(Sample),
    /// The connection of this generation closed: its notifications went
    /// with it.
    Closed(u64),
}

pub(super) type Subscriber = mpsc::UnboundedSender<Heard>;

/// A notification added: its handle, and the symbol's handle it goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Added {
    pub handle: u32,
    pub symbol: Option<u32>,
}

/// The notifications added on one connection, and whose each is.
#[derive(Clone, Default)]
pub(super) struct Registry {
    handles: Arc<Mutex<Handles>>,
    /// The connection's generation.
    generation: u64,
    closed: Arc<AtomicBool>,
}

#[derive(Default)]
struct Handles {
    /// The runtime they are of.
    runtime: Option<AmsAddr>,
    owners: HashMap<u32, (Added, Subscriber)>,
    /// Those whose gateway went without deleting them.
    dead: Vec<Added>,
}

impl Registry {
    pub fn new(generation: u64) -> Registry {
        Registry {
            generation,
            ..Registry::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, Handles> {
        self.handles.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the connection closed: its client is of no more use.
    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Hand out a client's notifications until it goes.
    pub fn serve<I>(&self, notifications: I, name: String) -> std::io::Result<()>
    where
        I: IntoIterator<Item = ads::notif::Notification> + Send + 'static,
    {
        let registry = self.clone();
        std::thread::Builder::new().name(name).spawn(move || {
            for notification in notifications {
                let mut handles = registry.lock();
                for sample in notification.samples() {
                    handles.hand(Sample {
                        handle: sample.handle,
                        data: sample.data.to_vec(),
                    });
                }
            }
            // The client's reader stopped: the connection closed.
            registry.close(&registry.lock());
        })?;
        Ok(())
    }

    /// Mark the connection closed and tell every gateway with
    /// notifications on it, once each and only the first time.
    fn close(&self, handles: &Handles) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut told: Vec<&Subscriber> = Vec::new();
        for (_, to) in handles.owners.values() {
            if !told.iter().any(|t| t.same_channel(to)) {
                let _ = to.send(Heard::Closed(self.generation));
                told.push(to);
            }
        }
    }

    /// Whether notifications of runtime `from` can be had here: those of
    /// the first runtime to ask.
    pub fn claim(&self, from: AmsAddr) -> bool {
        *self.lock().runtime.get_or_insert(from) == from
    }

    /// Take `added` for `to`.
    pub fn take(&self, added: Added, to: &Subscriber) {
        self.lock().owners.insert(added.handle, (added, to.clone()));
    }

    /// Forget `handles`: what each was.
    pub fn forget(&self, handles: &[u32]) -> Vec<Added> {
        let mut all = self.lock();
        handles
            .iter()
            .filter_map(|h| all.owners.remove(h).map(|(added, _)| added))
            .collect()
    }

    /// Those whose gateway went, to delete.
    pub fn dead(&self) -> Vec<Added> {
        std::mem::take(&mut self.lock().dead)
    }

    /// The client was let go: every one, and the runtime they are of, for
    /// deleting once a new connection is up. Their gateways are told now,
    /// as the dispatcher finds none left when the reader stops.
    pub fn drain(&self) -> Option<(AmsAddr, Vec<Added>)> {
        let mut all = self.lock();
        self.close(&all);
        let mut added: Vec<Added> = all.owners.drain().map(|(_, (a, _))| a).collect();
        added.append(&mut all.dead);
        let runtime = all.runtime.take()?;
        (!added.is_empty()).then_some((runtime, added))
    }
}

impl Handles {
    fn hand(&mut self, sample: Sample) {
        let Some((added, to)) = self.owners.get(&sample.handle) else {
            return;
        };
        let added = *added;
        if to.send(Heard::Sample(sample)).is_err() {
            self.owners.remove(&added.handle);
            self.dead.push(added);
        }
    }
}

/// A point to be sent when it changes: its symbol's name or where it is,
/// how many bytes, and how often the PLC looks.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Wanted {
    pub name: Option<String>,
    pub group: u32,
    pub offset: u32,
    pub length: usize,
    pub cycle: Duration,
}

/// A time as the notification's fields take it, in 100 ns, as Beckhoff's
/// AdsLib gives them to the PLC.
fn ticks(t: Duration) -> u32 {
    u32::try_from(t.as_nanos() / 100).unwrap_or(u32::MAX)
}

fn unserved(e: &ads::Error) -> bool {
    matches!(e, ads::Error::Ads(_, _, 0x701 | 0x702))
}

fn word(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// A handle for each name, or the PLC's refusal. None when it takes no
/// sum commands.
fn handles(device: Device<'_>, names: &[&str]) -> ads::Result<Option<Vec<Result<u32, u32>>>> {
    let mut out = Vec::with_capacity(names.len());
    for chunk in names.chunks(SUM_MOST) {
        let mut buffers = vec![[0u8; 4]; chunk.len()];
        let mut requests: Vec<WriteReadRequest<'_>> = chunk
            .iter()
            .zip(buffers.iter_mut())
            .map(|(name, buffer)| WriteReadRequest::new(HANDLE, 0, name.as_bytes(), buffer))
            .collect();
        match device.write_read_multi(&mut requests) {
            Ok(()) => {}
            Err(e) if unserved(&e) => {
                drop(requests);
                let made: Vec<u32> = out.iter().flatten().copied().collect();
                release(device, &made)?;
                return Ok(None);
            }
            Err(e) => {
                // Refused whole, on a connection that stays: give back
                // what earlier requests made.
                if matches!(e, ads::Error::Ads(..)) {
                    drop(requests);
                    let made: Vec<u32> = out.iter().flatten().copied().collect();
                    let _ = release(device, &made);
                }
                return Err(e);
            }
        }
        for r in &requests {
            out.push(match r.data() {
                Ok(data) if data.len() == 4 => Ok(word(data)),
                Ok(_) => Err(0x705),
                Err(e) => Err(super::symbols::code(&e).unwrap_or(0x700)),
            });
        }
    }
    Ok(Some(out))
}

/// Give symbol handles back, whatever the PLC says of each.
fn release(device: Device<'_>, handles: &[u32]) -> ads::Result<()> {
    for chunk in handles.chunks(SUM_MOST) {
        let bytes: Vec<[u8; 4]> = chunk.iter().map(|h| h.to_le_bytes()).collect();
        let mut requests: Vec<WriteRequest<'_>> = bytes
            .iter()
            .map(|b| WriteRequest::new(RELEASE, 0, b))
            .collect();
        match device.write_multi(&mut requests) {
            Ok(()) => {}
            Err(e) if unserved(&e) => {
                for b in &bytes {
                    match device.write(RELEASE, 0, b) {
                        Ok(()) | Err(ads::Error::Ads(..)) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Where a notification goes: index group, offset, and the symbol handle
/// it goes by.
type At = (u32, u32, Option<u32>);

/// Add `wanted`: each notification added, or the PLC's refusal code. None
/// when the PLC takes no sum commands for them.
pub(super) fn add(
    device: Device<'_>,
    wanted: &[Wanted],
) -> ads::Result<Option<Vec<Result<Added, u32>>>> {
    let names: Vec<&str> = wanted.iter().filter_map(|w| w.name.as_deref()).collect();
    let Some(symbols) = handles(device, &names)? else {
        return Ok(None);
    };
    let mut symbols = symbols.into_iter();
    let places: Vec<Result<At, u32>> = wanted
        .iter()
        .map(|w| match &w.name {
            None => Ok((w.group, w.offset, None)),
            Some(_) => match symbols.next().expect("a handle for each name") {
                Ok(h) => Ok((BY_HANDLE, h, Some(h))),
                Err(code) => Err(code),
            },
        })
        .collect();
    let asked: Vec<(usize, At)> = places
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.ok().map(|p| (i, p)))
        .collect();
    let mut out: Vec<Result<Added, u32>> =
        places.iter().map(|p| Err(p.err().unwrap_or(0))).collect();
    let mut done = Vec::new();
    // Symbol handles neither in a notification yet nor given back.
    let mut loose: Vec<u32> = asked.iter().filter_map(|(_, (_, _, s))| *s).collect();
    match add_each(device, wanted, &asked, &mut out, &mut done, &mut loose) {
        Ok(true) => Ok(Some(out)),
        // Not served: what was added, and every symbol handle, go back.
        Ok(false) => {
            delete(device, &done)?;
            release(device, &loose)?;
            Ok(None)
        }
        Err(e) => {
            // Refused whole, on a connection that stays: the same.
            if matches!(e, ads::Error::Ads(..)) {
                let _ = delete(device, &done);
                let _ = release(device, &loose);
            }
            Err(e)
        }
    }
}

/// Add `asked` in sum commands; false when the PLC takes none.
fn add_each(
    device: Device<'_>,
    wanted: &[Wanted],
    asked: &[(usize, At)],
    out: &mut [Result<Added, u32>],
    done: &mut Vec<Added>,
    loose: &mut Vec<u32>,
) -> ads::Result<bool> {
    for chunk in asked.chunks(SUM_MOST) {
        let mut write = Vec::with_capacity(40 * chunk.len());
        for &(i, (group, offset, _)) in chunk {
            write.extend(group.to_le_bytes());
            write.extend(offset.to_le_bytes());
            write.extend(
                u32::try_from(wanted[i].length)
                    .unwrap_or(u32::MAX)
                    .to_le_bytes(),
            );
            write.extend(ON_CHANGE.to_le_bytes());
            // Sent as soon as the change is seen.
            write.extend(0u32.to_le_bytes());
            write.extend(ticks(wanted[i].cycle).to_le_bytes());
            write.extend([0u8; 16]);
        }
        let mut read = vec![0u8; 8 * chunk.len()];
        let n = match device.write_read(ADD_MANY, chunk.len() as u32, &write, &mut read) {
            Ok(n) => n,
            Err(e) if unserved(&e) => 0,
            Err(e) => return Err(e),
        };
        if n < read.len() {
            return Ok(false);
        }
        for (&(i, (_, _, symbol)), r) in chunk.iter().zip(read.as_chunks::<8>().0) {
            let (code, handle) = (word(&r[..4]), word(&r[4..]));
            loose.retain(|s| Some(*s) != symbol);
            out[i] = if code == 0 {
                let added = Added { handle, symbol };
                done.push(added);
                Ok(added)
            } else {
                if let Some(s) = symbol {
                    release(device, &[s])?;
                }
                Err(code)
            };
        }
    }
    Ok(true)
}

/// Delete `added` and give back the symbol handles they went by, whatever
/// the PLC says of each.
pub(super) fn delete(device: Device<'_>, added: &[Added]) -> ads::Result<()> {
    for chunk in added.chunks(SUM_MOST) {
        let write: Vec<u8> = chunk.iter().flat_map(|a| a.handle.to_le_bytes()).collect();
        let mut read = vec![0u8; 4 * chunk.len()];
        match device.write_read(DELETE_MANY, chunk.len() as u32, &write, &mut read) {
            Ok(_) | Err(ads::Error::Ads(..)) => {}
            Err(e) => return Err(e),
        }
    }
    let symbols: Vec<u32> = added.iter().filter_map(|a| a.symbol).collect();
    release(device, &symbols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(handle: u32) -> Added {
        Added {
            handle,
            symbol: Some(handle + 100),
        }
    }

    #[test]
    fn times_go_in_100_ns() {
        assert_eq!(ticks(Duration::from_millis(1)), 10_000);
        assert_eq!(ticks(Duration::from_secs(1)), 10_000_000);
        assert_eq!(ticks(Duration::from_secs(3600)), u32::MAX);
    }

    #[test]
    fn a_sample_goes_to_its_handles_gateway_or_nowhere() {
        let registry = Registry::default();
        let sample = |handle| Sample {
            handle,
            data: vec![1, 2],
        };
        let (to, mut rx) = mpsc::unbounded_channel();
        // Before the handle is taken, and after it is forgotten: the PLC
        // may give the number to another.
        registry.lock().hand(sample(9));
        registry.take(added(9), &to);
        registry.lock().hand(sample(9));
        registry.forget(&[9]);
        registry.lock().hand(sample(9));
        registry.take(added(9), &to);
        match rx.try_recv().unwrap() {
            Heard::Sample(s) => assert_eq!((s.handle, s.data), (9, vec![1, 2])),
            other => panic!("{other:?}"),
        }
        assert!(rx.try_recv().is_err(), "one, while it was taken");
    }

    #[test]
    fn every_gateway_hears_once_when_the_connection_closes() {
        for reader_first in [true, false] {
            let registry = Registry::new(3);
            let (a, mut heard_a) = mpsc::unbounded_channel();
            let (b, mut heard_b) = mpsc::unbounded_channel();
            registry.take(added(1), &a);
            registry.take(added(2), &a);
            registry.take(added(3), &b);
            let (tx, rx) = std::sync::mpsc::channel::<ads::notif::Notification>();
            registry.serve(rx, "test".into()).unwrap();
            if reader_first {
                // The socket closed: the reader stops, then the client is
                // let go.
                drop(tx);
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while !registry.closed() {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(100));
                registry.drain();
            } else {
                // A failed call lets the client go while the reader runs.
                registry.drain();
                drop(tx);
                std::thread::sleep(Duration::from_millis(100));
            }
            for heard in [&mut heard_a, &mut heard_b] {
                let mut closes = 0;
                while let Ok(h) = heard.try_recv() {
                    assert!(matches!(h, Heard::Closed(3)), "{h:?}");
                    closes += 1;
                }
                assert_eq!(
                    closes, 1,
                    "once for each gateway, reader first {reader_first}"
                );
            }
        }
    }

    #[test]
    fn the_first_runtime_to_ask_has_the_notifications() {
        let registry = Registry::default();
        let net = ads::AmsNetId::new(5, 1, 2, 3, 1, 1);
        let (a, b) = (AmsAddr::new(net, 851), AmsAddr::new(net, 852));
        assert_eq!(registry.drain(), None);
        assert!(registry.claim(a));
        assert!(registry.claim(a));
        assert!(!registry.claim(b));
        let (to, rx) = mpsc::unbounded_channel();
        registry.take(added(7), &to);
        registry.take(added(8), &to);
        assert_eq!(registry.forget(&[7, 99]), vec![added(7)]);
        // A gateway that went without deleting its own.
        drop(rx);
        registry.lock().hand(Sample {
            handle: 8,
            data: vec![],
        });
        assert_eq!(registry.drain(), Some((a, vec![added(8)])));
        assert!(registry.claim(b), "a new client's are for any runtime");
    }
}

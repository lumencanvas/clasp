//! The listening thread: frames from the interface, or from a capture at
//! the pace it was recorded, through one subscriber per stream (the kit's,
//! which checks each stream's order, its time allowed to live and its
//! configuration revision), and what they say to the driver.

use iec61850_kit::common::{monotonic_now, Instant};
use iec61850_kit::net::{Link as Wire, LinkOptions};
use iec61850_kit::pcap::Capture;
use iec61850_kit::proto::data::Value as Mms;
use iec61850_kit::proto::ethernet::{Frame, FrameAddress, ETHERTYPE_GOOSE};
use iec61850_kit::proto::goose::{
    GoosePduView, SimulationMode, Subscriber, SubscriberConfig, SubscriberEvent, SubscriptionKey,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

use super::settings::Settings;

/// The longest the thread waits before looking whether it is still wanted.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// A stream to follow.
#[derive(Clone, Debug)]
pub(super) struct Wanted {
    pub gocb: String,
    /// Where its frames go, when known; learned from its first frame if not.
    pub key: Option<SubscriptionKey>,
    pub conf_rev: Option<u32>,
}

/// What the thread tells the driver.
#[derive(Debug)]
pub(super) enum Heard {
    /// A stream's values: a new state, or the state it holds heard again
    /// after it went dark or its publisher's commissioning flag changed.
    State {
        stream: usize,
        values: Vec<Mms>,
        simulated: bool,
        commissioning: bool,
    },
    /// A stream's values are no longer to be trusted.
    Dark { stream: usize, why: String },
    /// No more frames: the interface failed, or the capture ended.
    Ended(String),
}

/// What the subscribers and the interface have counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counted {
    /// Frames taken.
    pub frames: u64,
    /// New states among them.
    pub changes: u64,
    /// States a stream's numbering says were missed.
    pub missed: u64,
    /// Frames that went back in a stream's order: repeats, or a replay.
    pub replays: u64,
    pub malformed: u64,
    /// Times a stream went unheard past its time allowed to live.
    pub expiries: u64,
    /// Frames of a stream refused: the wrong configuration revision, a
    /// simulated frame while simulation is off, members miscounted.
    pub refused: u64,
    /// Frames the interface could not keep up with.
    pub dropped: u64,
}

/// The thread, as the driver holds it: dropping it stops the thread.
pub(super) struct Listening {
    pub heard: mpsc::Receiver<Heard>,
    pub counted: Arc<Mutex<Counted>>,
}

/// Where frames come from.
pub(super) enum Frames {
    Wire(Box<Wire>),
    Capture {
        frames: std::vec::IntoIter<(u64, Vec<u8>)>,
        next: Option<(u64, Vec<u8>)>,
        first: u64,
        started: std::time::Instant,
        /// The subscribers' clock when the capture started: each frame
        /// is heard at this plus its place in the capture.
        base: Instant,
    },
}

impl Frames {
    /// Open the interface or read the capture.
    pub(super) fn open(settings: &Settings, wanted: &[Wanted]) -> Result<Frames, String> {
        if let Some(path) = &settings.capture {
            return capture(path);
        }
        let iface = settings.interface.as_deref().unwrap_or_default();
        let mut options = LinkOptions::goose();
        // Every stream's group when each is known; GOOSE's whole range
        // when one is learned.
        if wanted.iter().all(|w| w.key.is_some()) && !wanted.is_empty() {
            let mut groups = Vec::new();
            for w in wanted.iter().filter_map(|w| w.key.as_ref()) {
                if !groups.contains(&w.dst) {
                    groups.push(w.dst);
                }
            }
            for group in groups {
                options = options.join(group);
            }
        }
        Wire::open(iface, &options)
            .map(|w| Frames::Wire(Box::new(w)))
            .map_err(|e| opening(iface, &e.to_string()))
    }

    /// The next frame, within `wait`: `Ok(None)` when none came.
    pub(super) fn next(
        &mut self,
        wait: Duration,
        take: &mut dyn FnMut(Instant, &[u8]),
        dropped: &mut u64,
    ) -> Result<bool, String> {
        match self {
            Frames::Wire(wire) => {
                let got = wire.recv(Some(wait)).map_err(|e| format!("{e}"))?;
                let Some(rx) = got else {
                    return Ok(false);
                };
                if rx.truncated {
                    *dropped += 1;
                } else {
                    take(rx.at, rx.frame);
                }
                Ok(true)
            }
            Frames::Capture {
                frames,
                next,
                first,
                started,
                base,
            } => {
                if next.is_none() {
                    *next = frames.next();
                }
                let Some((at, _)) = next else {
                    return Err("the capture has played to its end".into());
                };
                let due = *started + Duration::from_nanos(at.saturating_sub(*first));
                let now = std::time::Instant::now();
                if due > now {
                    std::thread::sleep((due - now).min(wait));
                    if std::time::Instant::now() < due {
                        return Ok(false);
                    }
                }
                if let Some((at, frame)) = next.take() {
                    take(base.plus_nanos(at.saturating_sub(*first)), &frame);
                }
                Ok(true)
            }
        }
    }

    /// The subscribers' clock. A capture keeps its own: time passes as it
    /// plays, but not past the next frame before that frame is heard, so a
    /// frame played late (a busy machine) does not make its stream look
    /// silent, while a stream the capture has no frames of still expires.
    fn now(&mut self) -> Instant {
        match self {
            Frames::Wire(_) => monotonic_now(),
            Frames::Capture {
                frames,
                next,
                first,
                started,
                base,
            } => {
                if next.is_none() {
                    *next = frames.next();
                }
                let played = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
                let real = base.plus_nanos(played);
                match next {
                    Some((at, _)) => real.min(base.plus_nanos(at.saturating_sub(*first))),
                    None => real,
                }
            }
        }
    }

    fn dropped(&mut self) -> u64 {
        match self {
            Frames::Wire(wire) => wire.stats().map(|s| s.dropped).unwrap_or(0),
            Frames::Capture { .. } => 0,
        }
    }
}

fn capture(path: &PathBuf) -> Result<Frames, String> {
    let read = Capture::read(path).map_err(|e| format!("capture {}: {e}", path.display()))?;
    let first = read.frames.first().map_or(0, |(at, _)| *at);
    Ok(Frames::Capture {
        frames: read.frames.into_iter(),
        next: None,
        first,
        started: std::time::Instant::now(),
        base: monotonic_now(),
    })
}

/// Why `iface` could not be opened, and what to do about it.
fn opening(iface: &str, why: &str) -> String {
    let lower = why.to_lowercase();
    let hint = if lower.contains("not permitted") || lower.contains("permission denied") {
        if cfg!(target_os = "linux") {
            ": listening to Ethernet needs root, or CAP_NET_RAW \
             (setcap cap_net_raw+ep on the program, or AmbientCapabilities in its unit)"
        } else {
            ": listening to Ethernet needs root, or read access to /dev/bpf* \
             (as Wireshark's ChmodBPF gives)"
        }
    } else if lower.contains("unsupported") || lower.contains("not supported") {
        ": this system has no raw Ethernet the gateway can use (Linux, macOS and FreeBSD do)"
    } else {
        ""
    };
    format!("listening on {iface}: {why}{hint}")
}

/// Start listening for `wanted`, once the frames' source is open.
pub(super) async fn start(settings: &Settings, wanted: Vec<Wanted>) -> Result<Listening, String> {
    let (to, heard) = mpsc::channel(1024);
    let counted = Arc::new(Mutex::new(Counted::default()));
    let (opened, ready) = oneshot::channel();
    let settings = settings.clone();
    let shared = Arc::clone(&counted);
    std::thread::Builder::new()
        .name("goose".into())
        .spawn(move || match Frames::open(&settings, &wanted) {
            Ok(frames) => {
                let _ = opened.send(Ok(()));
                listen(frames, wanted, settings.simulation, &to, &shared);
            }
            Err(why) => {
                let _ = opened.send(Err(why));
            }
        })
        .map_err(|e| format!("starting the GOOSE listener: {e}"))?;
    ready
        .await
        .map_err(|_| "the GOOSE listener stopped".to_string())??;
    Ok(Listening { heard, counted })
}

/// A stream, as the thread follows it.
struct Followed {
    gocb: String,
    conf_rev: Option<u32>,
    sub: Option<Subscriber>,
    /// Its last values, and whether they were simulated.
    last: Option<(Vec<Mms>, bool)>,
    dark: bool,
    commissioning: bool,
    /// Why its frames are being refused, to say when it goes dark.
    refused: Option<String>,
}

fn subscriber(key: SubscriptionKey, conf_rev: Option<u32>, simulation: bool) -> Subscriber {
    let mut config = SubscriberConfig::new(key).with_simulation(if simulation {
        SimulationMode::Preferred
    } else {
        SimulationMode::Off
    });
    if let Some(rev) = conf_rev {
        config = config.with_conf_rev(rev);
    }
    Subscriber::new(config)
}

fn listen(
    mut frames: Frames,
    wanted: Vec<Wanted>,
    simulation: bool,
    to: &mpsc::Sender<Heard>,
    counted: &Mutex<Counted>,
) {
    let mut streams: Vec<Followed> = wanted
        .into_iter()
        .map(|w| Followed {
            sub: w.key.map(|k| subscriber(k, w.conf_rev, simulation)),
            gocb: w.gocb,
            conf_rev: w.conf_rev,
            last: None,
            dark: false,
            commissioning: false,
            refused: None,
        })
        .collect();
    let mut out = Vec::new();
    let mut dropped = 0u64;
    let mut counted_at = std::time::Instant::now();
    loop {
        if to.is_closed() {
            return;
        }
        let now = frames.now();
        let mut wait = LOOK_EVERY;
        for s in &mut streams {
            if let Some(sub) = &mut s.sub {
                match sub.next_timeout() {
                    Some(at) if at <= now => sub.on_timeout(now),
                    Some(at) => wait = wait.min(Duration::from_nanos(at.nanos_since(now))),
                    None => {}
                }
            }
        }
        for (i, s) in streams.iter_mut().enumerate() {
            hear(i, s, &mut out);
        }
        let mut take = |at: Instant, frame: &[u8]| feed(&mut streams, simulation, at, frame);
        let next = frames.next(wait, &mut take, &mut dropped);
        for (i, s) in streams.iter_mut().enumerate() {
            hear(i, s, &mut out);
        }
        if let Err(why) = &next {
            out.push(Heard::Ended(why.clone()));
        }
        for heard in out.drain(..) {
            if to.blocking_send(heard).is_err() {
                return;
            }
        }
        if next.is_err() || counted_at.elapsed() >= Duration::from_millis(250) {
            counted_at = std::time::Instant::now();
            let total = count(&streams, dropped + frames.dropped());
            if let Ok(mut c) = counted.lock() {
                *c = total;
            }
        }
        if next.is_err() {
            return;
        }
    }
}

/// Take one frame: learn a stream's address from it if need be, then give
/// it to the subscribers it is addressed to.
fn feed(streams: &mut [Followed], simulation: bool, at: Instant, frame: &[u8]) {
    let Some(address) = FrameAddress::peek(frame) else {
        return;
    };
    if address.ethertype != ETHERTYPE_GOOSE {
        return;
    }
    if streams.iter().any(|s| s.sub.is_none()) {
        if let Ok(parsed) = Frame::parse(frame) {
            if let Ok(pdu) = GoosePduView::parse(parsed.apdu) {
                for s in streams
                    .iter_mut()
                    .filter(|s| s.sub.is_none() && s.gocb == pdu.gocb_ref)
                {
                    let key = SubscriptionKey {
                        dst: parsed.dst,
                        appid: parsed.appid,
                        gocb_ref: s.gocb.clone(),
                    };
                    s.sub = Some(subscriber(key, s.conf_rev, simulation));
                }
            }
        }
    }
    for s in streams.iter_mut() {
        if let Some(sub) = &mut s.sub {
            let key = &sub.config().key;
            if key.dst == address.dst && key.appid == address.appid {
                sub.on_frame(at, frame);
            }
        }
    }
}

/// What stream `i`'s subscriber has to say, as the driver takes it.
fn hear(i: usize, s: &mut Followed, out: &mut Vec<Heard>) {
    let Some(sub) = &mut s.sub else {
        return;
    };
    while let Some(event) = sub.poll_event() {
        match event {
            SubscriberEvent::NewState {
                values, simulation, ..
            } => {
                s.refused = None;
                s.dark = false;
                s.commissioning = sub.needs_commissioning();
                s.last = Some((values.clone(), simulation));
                out.push(Heard::State {
                    stream: i,
                    values,
                    simulated: simulation,
                    commissioning: s.commissioning,
                });
            }
            SubscriberEvent::Retransmission { .. } if s.dark => {
                // Heard again after going dark, its state unchanged.
                s.dark = false;
                if let Some((values, simulated)) = &s.last {
                    out.push(Heard::State {
                        stream: i,
                        values: values.clone(),
                        simulated: *simulated,
                        commissioning: s.commissioning,
                    });
                }
            }
            SubscriberEvent::Expired => {
                s.dark = true;
                let why = s.refused.clone().unwrap_or_else(|| {
                    format!("no GOOSE from {} within its time allowed to live", s.gocb)
                });
                out.push(Heard::Dark { stream: i, why });
            }
            SubscriberEvent::ConfRevMismatch { received, expected } => {
                let why = format!(
                    "{} sends confRev {received} where {expected} is expected: its \
                     publisher's configuration has changed, so its members may have too",
                    s.gocb
                );
                s.refused = Some(why.clone());
                s.dark = true;
                out.push(Heard::Dark { stream: i, why });
            }
            SubscriberEvent::IgnoredSimulation => {
                s.refused = Some(format!(
                    "{} sends simulated (test) GOOSE, taken only with simulation on",
                    s.gocb
                ));
            }
            _ => {}
        }
    }
    // The commissioning flag changes without a new state.
    let commissioning = sub.needs_commissioning();
    if commissioning != s.commissioning {
        s.commissioning = commissioning;
        if let (false, Some((values, simulated))) = (s.dark, &s.last) {
            out.push(Heard::State {
                stream: i,
                values: values.clone(),
                simulated: *simulated,
                commissioning,
            });
        }
    }
}

fn count(streams: &[Followed], dropped: u64) -> Counted {
    let mut c = Counted {
        dropped,
        ..Counted::default()
    };
    for stats in streams
        .iter()
        .filter_map(|s| s.sub.as_ref())
        .map(Subscriber::stats)
    {
        c.frames += stats.accepted;
        c.changes += stats.state_changes;
        c.missed += stats.states_missed;
        c.replays += stats.replays;
        c.malformed += stats.malformed;
        c.expiries += stats.expiries;
        c.refused += stats.conf_rev_dropped
            + stats.simulation_dropped
            + stats.simulation_mismatches
            + stats.member_count_mismatches;
    }
    c
}

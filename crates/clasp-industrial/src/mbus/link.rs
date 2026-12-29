//! The bus as the gateway drives it: mbus-kit's master state machines
//! over a serial port or a TCP stream, with tokio doing the waiting.
//!
//! Every request goes out after what is still waiting on the line is
//! dropped. A converter that echoes sends the request back first, which is
//! cut off. The reply is read until the line has been quiet for a few
//! character times, so two meters answering at once show as bytes behind
//! a frame (garbled), as mbus-kit wants them.

use mbus_kit::master::{Event, Outcome, Readout, Request, Search, SecondaryAddress, Target};
use mbus_kit::wired::{self, Scan};
use mbus_kit::Address;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;

use super::settings::{Interface, Settings};

/// A port: a serial device or a TCP stream.
pub trait Port: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Port for T {}

/// The quiet time that ends a reply, before the character times.
const IDLE: Duration = Duration::from_millis(40);
/// Bytes of switching noise allowed in front of an echo.
const ECHO_NOISE: usize = 4;
/// The most bytes a reply is read for: an echo, a 261-byte frame and noise.
const MOST: usize = 512;

/// What a readout of one meter gave.
#[derive(Clone, Debug)]
pub struct ReadOut {
    /// Each telegram's whole frame, in the order they came.
    pub frames: Vec<Vec<u8>>,
    pub outcome: Outcome,
}

/// What a search of the bus found.
#[derive(Clone, Debug, Default)]
pub struct Searched {
    pub meters: Vec<Address>,
    /// Identification numbers several meters share.
    pub ambiguous: Vec<SecondaryAddress>,
    /// Selections a meter took but whose read named no meter.
    pub unreadable: Vec<SecondaryAddress>,
    pub complete: bool,
    /// Where the search stopped when its time ran out: the digits it was
    /// about to try, to go on from.
    pub stopped_at: Option<Vec<u8>>,
}

pub struct Bus {
    port: Box<dyn Port>,
    settings: Settings,
    tcp: bool,
}

impl Bus {
    pub async fn open(settings: &Settings) -> Result<Bus, String> {
        let (port, tcp): (Box<dyn Port>, bool) = match &settings.interface {
            Interface::Serial(path) => {
                use tokio_serial::SerialPortBuilderExt;
                let port = tokio_serial::new(path, settings.baud.bits_per_second())
                    .data_bits(tokio_serial::DataBits::Eight)
                    .parity(tokio_serial::Parity::Even)
                    .stop_bits(tokio_serial::StopBits::One)
                    .open_native_async()
                    .map_err(|e| format!("{path}: {e}"))?;
                (Box::new(port), false)
            }
            Interface::Tcp(addr) => {
                let stream = tokio::time::timeout(
                    settings.connect_timeout,
                    tokio::net::TcpStream::connect(addr),
                )
                .await
                .map_err(|_| format!("{addr} did not answer"))?
                .map_err(|e| format!("{addr}: {e}"))?;
                stream.set_nodelay(true).ok();
                (Box::new(stream), true)
            }
        };
        Ok(Bus {
            port,
            settings: settings.clone(),
            tcp,
        })
    }

    /// Read every telegram of the meter `target` names. An error is the
    /// port's: a meter that does not answer is an outcome.
    pub async fn readout(&mut self, target: Target) -> Result<ReadOut, String> {
        let mut readout = Readout::new(target).retries(self.settings.retries);
        let mut frames = Vec::new();
        let mut retried = false;
        while let Some(request) = readout.next_request() {
            self.send(&request).await?;
            if !request.expects_reply() {
                readout.timeout(&[]);
                continue;
            }
            let reply = self.collect(&request).await?;
            // Noise in front of the frame is dropped; bytes behind it stay
            // and make the reply garbled, as does a cut-off frame.
            let (event, frame) = match wired::scan_ended(&reply) {
                Scan::Frame { skip, len, .. } => (
                    readout.reply(reply.get(skip..).unwrap_or_default()),
                    reply.get(skip..skip + len),
                ),
                Scan::NeedMore { .. } => (readout.timeout(&reply), None),
            };
            let answered = matches!(event, Event::Telegram(_) | Event::Acknowledged);
            if let Event::Telegram(_) = event {
                frames.push(frame.unwrap_or_default().to_vec());
            }
            if answered && retried {
                // A meter slower than the wait answers the try before too:
                // take that answer off the line, or it would be read as the
                // reply to the next request.
                self.collect(&request).await?;
            }
            retried = matches!(event, Event::Retrying);
        }
        let outcome = readout.outcome().unwrap_or(Outcome::NoReply {
            heard: mbus_kit::master::Heard::Nothing,
        });
        Ok(ReadOut { frames, outcome })
    }

    /// Find the meters on the bus by secondary address, from `from` (the
    /// digits a search that stopped was about to try; the start when
    /// empty), for about `budget`: past it the search stops at the next
    /// digits it moves to, so a look fits the time a host gives it. It
    /// stops only there, never between the tries of one, so each step gets
    /// further than the last.
    pub async fn search(&mut self, from: &[u8], budget: Duration) -> Result<Searched, String> {
        let mut search = Search::new().max_selections(MAX_SELECTIONS);
        skip_to(&mut search, from);
        let until = Instant::now() + budget;
        let mut found = Searched::default();
        let mut moved = false;
        loop {
            let running = !search.is_complete() && search.selections() < MAX_SELECTIONS;
            if running && moved && Instant::now() >= until {
                found.stopped_at = Some(digits(&search));
                // Leave no meter selected, as the search's own end does.
                let deselect = mbus_kit::master::deselect();
                self.send(&deselect).await?;
                self.collect(&deselect).await?;
                break;
            }
            let probed = digits(&search);
            let Some(request) = search.next_request() else {
                break;
            };
            self.send(&request).await?;
            let reply = self.collect(&request).await?;
            let reply = match wired::scan_ended(&reply) {
                Scan::Frame { skip, .. } => reply.get(skip..).unwrap_or_default(),
                Scan::NeedMore { .. } => &reply[..],
            };
            let event = if reply.is_empty() {
                search.timeout(reply)
            } else {
                search.reply(reply)
            };
            // A retry, or a meter selected and about to be read, stays on
            // the same digits.
            moved = digits(&search) != probed;
            match event {
                Event::Found(meter) => found.meters.push(meter),
                Event::Ambiguous(id) => found.ambiguous.push(id),
                Event::Unreadable(id) => found.unreadable.push(id),
                Event::NeedMore => {
                    search.timeout(reply);
                }
                _ => {}
            }
        }
        found.complete = search.is_complete();
        Ok(found)
    }

    async fn send(&mut self, request: &Request) -> Result<(), String> {
        // Drop what is still on the line: a late reply, an echo, noise.
        let mut chunk = [0u8; 256];
        for _ in 0..=MOST / chunk.len() {
            match tokio::time::timeout(Duration::from_millis(1), self.port.read(&mut chunk)).await {
                Ok(Ok(0)) if self.tcp => return Err("the gateway closed the connection".into()),
                Ok(Ok(0)) | Err(_) => break,
                Ok(Ok(_)) => continue,
                Ok(Err(e)) => return Err(e.to_string()),
            }
        }
        self.port
            .write_all(request.bytes())
            .await
            .map_err(|e| e.to_string())?;
        self.port.flush().await.map_err(|e| e.to_string())
    }

    /// The reply to `request`: what came after its echo, up to a quiet line.
    async fn collect(&mut self, request: &Request) -> Result<Vec<u8>, String> {
        let baud = self.settings.baud;
        let slack = self.settings.slack;
        let idle = IDLE.max(slack) + transfer(3, baud);
        // The wait runs from the request's last bit, which a USB converter
        // or a socket has not sent yet when the write returns.
        let first = Instant::now()
            + transfer(request.bytes().len(), baud)
            + Duration::from_millis(u64::from(request.timeout_ms(baud)))
            + slack;
        let hard = first + transfer(MOST, baud) + idle + slack;
        let sent = request.bytes();
        let mut rx: Vec<u8> = Vec::with_capacity(MOST);
        let mut start = 0;
        let mut until = first;
        let mut chunk = [0u8; 256];
        loop {
            let now = Instant::now();
            if rx.len() >= MOST || now >= hard || now >= until {
                break;
            }
            let read = tokio::time::timeout_at(until.min(hard), self.port.read(&mut chunk)).await;
            match read {
                Err(_) => break,
                Ok(Ok(0)) if self.tcp => return Err("the gateway closed the connection".into()),
                Ok(Ok(0)) => tokio::time::sleep(Duration::from_millis(1)).await,
                Ok(Ok(n)) => {
                    rx.extend_from_slice(&chunk[..n]);
                    if start == 0 {
                        if let Some(at) = rx
                            .windows(sent.len())
                            .take(ECHO_NOISE + 1)
                            .position(|w| w == sent)
                        {
                            start = at + sent.len();
                            until = first.max(Instant::now() + idle);
                            continue;
                        }
                    }
                    if rx.len() > start {
                        until = Instant::now() + idle;
                    }
                }
                Ok(Err(e)) => return Err(e.to_string()),
            }
        }
        Ok(rx.split_off(start.min(rx.len())))
    }
}

/// The most selections one search sends: a bus of 60 meters needs at most
/// 10 × 8 × 61 = 4880; past it the line is taken to be noise.
const MAX_SELECTIONS: u32 = 5_000;

/// The digits `search` is about to try.
fn digits(search: &Search) -> Vec<u8> {
    search.probe().digits.iter().map_while(|d| *d).collect()
}

/// Bring `search` to the digits `to` without a word on the line: what
/// comes before them answered nothing, and each shorter run of them
/// answered garbled, as several meters do, which takes the search a digit
/// deeper. A search that stopped there was in the same place.
fn skip_to(search: &mut Search, to: &[u8]) {
    if to.is_empty() || to.len() > 8 || to.iter().any(|d| *d > 9) {
        return;
    }
    loop {
        let at = digits(search);
        if at == to || search.is_complete() || search.next_request().is_none() {
            return;
        }
        if to.starts_with(&at) {
            search.timeout(&[0xFF]);
        } else {
            while matches!(search.timeout(&[]), Event::Retrying) {}
        }
    }
}

/// How long `bytes` characters take on the line: 11 bits each (8E1).
pub fn transfer(bytes: usize, baud: mbus_kit::master::Baud) -> Duration {
    let bits = (bytes as u64).saturating_mul(11);
    Duration::from_millis(bits.saturating_mul(1000) / u64::from(baud.bits_per_second()).max(1))
}

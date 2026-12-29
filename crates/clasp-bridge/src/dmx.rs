//! DMX-512 bridge (USB DMX interfaces)
//!
//! Sends one universe to a USB DMX interface:
//!
//! - ENTTEC DMX USB Pro (and compatible widgets): the interface does the DMX
//!   timing itself; the bridge sends it "Output Only Send DMX" messages.
//! - ENTTEC Open DMX USB and other plain FTDI cables: the bridge drives the
//!   line itself at 250000 baud, 8N2, with a break and mark-after-break
//!   before each frame.
//! - Virtual: no hardware, for testing.
//!
//! Signals are SETs to `{namespace}/{universe}/{channel}` with channels 1 to
//! 512 and values 0 to 255 (see [`crate::mapping::dmx_level`]: every number
//! is a level, floats are rounded, other values set 0). The bridge sends
//! the whole universe at the refresh rate, as DMX expects, and reopens the
//! port if it goes away. Hardware interfaces run at 1 to 44 Hz; the virtual
//! interface at any rate from 0.01 Hz.

use async_trait::async_trait;
use clasp_core::Message;
use parking_lot::Mutex;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};

mod ports;
pub use ports::PortInfo;

/// Slots in a DMX-512 universe, after the start code.
pub const DMX_SLOTS: usize = 512;

/// A whole universe.
pub type DmxFrame = [u8; DMX_SLOTS];

/// DMX interface type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DmxInterfaceType {
    /// ENTTEC DMX USB Pro
    EnttecPro,
    /// ENTTEC Open DMX USB
    EnttecOpen,
    /// Generic FTDI-based
    Ftdi,
    /// Virtual (for testing)
    #[default]
    Virtual,
}

impl DmxInterfaceType {
    /// Parse the names used in bridge configs: `enttec-pro`, `open-dmx`
    /// (or `enttec-open`), `ftdi`, `virtual`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().replace('_', "-").as_str() {
            "enttec-pro" | "enttec" | "usb-pro" | "pro" => Some(Self::EnttecPro),
            "open-dmx" | "enttec-open" | "opendmx" => Some(Self::EnttecOpen),
            "ftdi" => Some(Self::Ftdi),
            "virtual" | "none" => Some(Self::Virtual),
            _ => None,
        }
    }
}

/// DMX bridge configuration
#[derive(Debug, Clone)]
pub struct DmxBridgeConfig {
    /// Serial port path
    pub port: Option<String>,
    /// Interface type
    pub interface_type: DmxInterfaceType,
    /// Universe number (for multi-universe setups)
    pub universe: u16,
    /// Address namespace
    pub namespace: String,
    /// Refresh rate in Hz
    pub refresh_rate: f64,
}

impl Default for DmxBridgeConfig {
    fn default() -> Self {
        Self {
            port: None,
            interface_type: DmxInterfaceType::Virtual,
            universe: 0,
            namespace: "/dmx".to_string(),
            refresh_rate: 44.0, // Standard DMX refresh
        }
    }
}

// ============================================================================
// Wire formats
// ============================================================================

const ENTTEC_START: u8 = 0x7E;
const ENTTEC_END: u8 = 0xE7;
/// "Output Only Send DMX Packet Request".
const ENTTEC_SEND_DMX: u8 = 6;

/// An ENTTEC DMX USB Pro message that sends `frame` with a null start code.
pub fn enttec_pro_packet(frame: &DmxFrame) -> Vec<u8> {
    let len = (DMX_SLOTS + 1) as u16;
    let mut packet = Vec::with_capacity(DMX_SLOTS + 6);
    packet.push(ENTTEC_START);
    packet.push(ENTTEC_SEND_DMX);
    packet.extend_from_slice(&len.to_le_bytes());
    packet.push(0x00);
    packet.extend_from_slice(frame);
    packet.push(ENTTEC_END);
    packet
}

/// Break before each frame on a raw line (the standard asks for at least
/// 88 us; 176 us is the common transmitter value).
pub const BREAK: Duration = Duration::from_micros(176);
/// Mark after break (at least 12 us).
pub const MARK_AFTER_BREAK: Duration = Duration::from_micros(16);
/// Time the start code and 512 slots take on the wire at 250000 baud 8N2
/// (11 bits a slot).
pub const FRAME_WIRE_TIME: Duration = Duration::from_micros(513 * 44);

/// Highest refresh rate a USB interface is driven at: a full frame with its
/// break takes about 22.8 ms on the wire, so DMX tops out near 44 Hz.
pub const MAX_HARDWARE_REFRESH_RATE: f64 = 44.0;
/// Lowest refresh rate for a USB interface. DMX receivers expect a frame at
/// least about once a second and may let go of their outputs otherwise.
pub const MIN_HARDWARE_REFRESH_RATE: f64 = 1.0;
/// Lowest refresh rate for the virtual output (a frame every 100 s).
pub const MIN_REFRESH_RATE: f64 = 0.01;

/// The time between frames for `interface` at `refresh_rate` Hz, or why the
/// rate is not usable. Hardware outputs take 1 to 44 Hz. The virtual output
/// takes any rate from 0.01 Hz up, as it did before USB output existed; it
/// does nothing, so it never runs more often than every millisecond.
pub fn frame_interval(
    interface: DmxInterfaceType,
    refresh_rate: f64,
) -> std::result::Result<Duration, String> {
    if !refresh_rate.is_finite() || refresh_rate < MIN_REFRESH_RATE {
        return Err(format!(
            "DMX refresh rate must be a number of Hz of at least {}, not {}",
            MIN_REFRESH_RATE, refresh_rate
        ));
    }
    if interface != DmxInterfaceType::Virtual
        && !(MIN_HARDWARE_REFRESH_RATE..=MAX_HARDWARE_REFRESH_RATE).contains(&refresh_rate)
    {
        return Err(format!(
            "DMX refresh rate for a USB interface must be {} to {} Hz, not {}",
            MIN_HARDWARE_REFRESH_RATE, MAX_HARDWARE_REFRESH_RATE, refresh_rate
        ));
    }
    let interval = Duration::from_secs_f64(1.0 / refresh_rate);
    Ok(if interface == DmxInterfaceType::Virtual {
        interval.max(Duration::from_millis(1))
    } else {
        interval
    })
}

/// A serial line DMX goes out on.
pub trait DmxLine: Send {
    /// Write all of `bytes` and wait until they have left the port.
    fn write_and_drain(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Hold the line in break (low) or release it.
    fn set_break(&mut self, on: bool) -> io::Result<()>;
}

/// Something that puts a universe on the wire.
pub trait DmxOutput: Send {
    fn send(&mut self, frame: &DmxFrame) -> io::Result<()>;
}

/// An ENTTEC DMX USB Pro: the widget generates the DMX signal.
pub struct EnttecPro<L>(pub L);

impl<L: DmxLine> DmxOutput for EnttecPro<L> {
    fn send(&mut self, frame: &DmxFrame) -> io::Result<()> {
        self.0.write_and_drain(&enttec_pro_packet(frame))
    }
}

/// A raw FTDI line (Open DMX USB): break, mark after break, then the null
/// start code and the slots at 250000 baud 8N2.
///
/// `send` returns only once the frame has had time to leave the wire. Some
/// drivers report a flush done while the adapter's FIFO still holds the end
/// of the frame; a break sent then would cut off the last channels.
pub struct RawDmx<L>(pub L);

impl<L: DmxLine> DmxOutput for RawDmx<L> {
    fn send(&mut self, frame: &DmxFrame) -> io::Result<()> {
        self.0.set_break(true)?;
        std::thread::sleep(BREAK);
        self.0.set_break(false)?;
        std::thread::sleep(MARK_AFTER_BREAK);
        let mut bytes = Vec::with_capacity(DMX_SLOTS + 1);
        bytes.push(0x00);
        bytes.extend_from_slice(frame);
        let started = Instant::now();
        self.0.write_and_drain(&bytes)?;
        if let Some(rest) = FRAME_WIRE_TIME.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
        Ok(())
    }
}

/// No hardware.
struct VirtualOutput;

impl DmxOutput for VirtualOutput {
    fn send(&mut self, _frame: &DmxFrame) -> io::Result<()> {
        Ok(())
    }
}

// ============================================================================
// Serial ports
// ============================================================================

struct SerialLine(Box<dyn serialport::SerialPort>);

fn io_error(e: serialport::Error) -> io::Error {
    io::Error::other(e.to_string())
}

impl DmxLine for SerialLine {
    fn write_and_drain(&mut self, bytes: &[u8]) -> io::Result<()> {
        use std::io::Write;
        self.0.write_all(bytes)?;
        // On POSIX, flush waits for the output queue to drain, so the next
        // break cannot cut into this frame.
        self.0.flush()
    }

    fn set_break(&mut self, on: bool) -> io::Result<()> {
        if on {
            self.0.set_break().map_err(io_error)
        } else {
            self.0.clear_break().map_err(io_error)
        }
    }
}

/// Open the output for `interface` on `port`.
pub fn open_output(
    interface: DmxInterfaceType,
    port: Option<&str>,
) -> io::Result<Box<dyn DmxOutput>> {
    use serialport::{DataBits, FlowControl, Parity, StopBits};

    if interface == DmxInterfaceType::Virtual {
        return Ok(Box::new(VirtualOutput));
    }
    let path = port.filter(|p| !p.is_empty()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a USB DMX interface needs a serial port",
        )
    })?;
    let builder = match interface {
        // The widget ignores the baud rate of its virtual COM port.
        DmxInterfaceType::EnttecPro => serialport::new(path, 57_600),
        _ => serialport::new(path, 250_000)
            .data_bits(DataBits::Eight)
            .stop_bits(StopBits::Two)
            .parity(Parity::None),
    }
    .flow_control(FlowControl::None)
    .timeout(Duration::from_secs(1));
    let line = SerialLine(
        builder
            .open()
            .map_err(|e| io::Error::new(io::ErrorKind::NotFound, format!("{}: {}", path, e)))?,
    );
    Ok(match interface {
        DmxInterfaceType::EnttecPro => Box::new(EnttecPro(line)),
        _ => Box::new(RawDmx(line)),
    })
}

// ============================================================================
// Output loop
// ============================================================================

/// How long to wait before reopening a port that failed.
const REOPEN_AFTER: Duration = Duration::from_secs(1);

enum DmxCommand {
    Stop,
}

/// Send the universe every `interval` until told to stop. When a send
/// fails, report it, drop the output and reopen it with `open` every
/// `REOPEN_AFTER` until that works.
fn output_loop(
    mut output: Option<Box<dyn DmxOutput>>,
    mut open: impl FnMut() -> io::Result<Box<dyn DmxOutput>>,
    commands: std::sync::mpsc::Receiver<DmxCommand>,
    state: Arc<Mutex<DmxFrame>>,
    interval: Duration,
    events: mpsc::Sender<BridgeEvent>,
    reopen_after: Duration,
) {
    use std::sync::mpsc::RecvTimeoutError;

    let mut next_frame = Instant::now();
    let mut next_open = Instant::now();
    loop {
        let wait = next_frame.saturating_duration_since(Instant::now());
        match commands.recv_timeout(wait) {
            Ok(DmxCommand::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        next_frame += interval;
        let now = Instant::now();
        if next_frame < now {
            // Fell behind (a slow write); do not burst to catch up.
            next_frame = now + interval;
        }

        if output.is_none() && now >= next_open {
            match open() {
                Ok(o) => {
                    info!("DMX output reopened");
                    output = Some(o);
                    let _ = events.try_send(BridgeEvent::Connected);
                }
                Err(e) => {
                    debug!("DMX output still unavailable: {}", e);
                    // From the end of the attempt: an open that takes a
                    // while must not shorten the gap before the next one.
                    next_open = Instant::now() + reopen_after;
                }
            }
        }
        let Some(out) = output.as_mut() else {
            continue;
        };
        let frame = *state.lock();
        if let Err(e) = out.send(&frame) {
            warn!("DMX output failed: {}", e);
            output = None;
            next_open = Instant::now() + reopen_after;
            let _ = events.try_send(BridgeEvent::Error(format!("DMX output failed: {}", e)));
            let _ = events.try_send(BridgeEvent::Disconnected {
                reason: Some(e.to_string()),
            });
        }
    }
    debug!("DMX output loop stopped");
}

// ============================================================================
// Bridge
// ============================================================================

/// DMX-512 to Clasp bridge
pub struct DmxBridge {
    config: BridgeConfig,
    dmx_config: DmxBridgeConfig,
    running: Arc<Mutex<bool>>,
    tx: Option<mpsc::Sender<BridgeEvent>>,
    stop: Option<std::sync::mpsc::Sender<DmxCommand>>,
    /// Current DMX values
    dmx_state: Arc<Mutex<DmxFrame>>,
    /// Output thread handle
    output_thread: Option<std::thread::JoinHandle<()>>,
}

impl DmxBridge {
    pub fn new(dmx_config: DmxBridgeConfig) -> Self {
        let config = BridgeConfig {
            name: format!("DMX Bridge (Universe {})", dmx_config.universe),
            protocol: "dmx".to_string(),
            bidirectional: false, // DMX is output-only
            ..Default::default()
        };

        Self {
            config,
            dmx_config,
            running: Arc::new(Mutex::new(false)),
            tx: None,
            stop: None,
            dmx_state: Arc::new(Mutex::new([0u8; DMX_SLOTS])),
            output_thread: None,
        }
    }

    /// Serial ports a USB DMX interface may be on. See also
    /// [`DmxBridge::describe_ports`], which says which are USB.
    pub fn list_ports() -> Result<Vec<String>> {
        let ports = serialport::available_ports()
            .map_err(|e| BridgeError::Other(format!("Cannot list serial ports: {}", e)))?;
        Ok(ports.into_iter().map(|p| p.port_name).collect())
    }

    /// Set a single channel value
    pub fn set_channel(&self, channel: u16, value: u8) {
        if channel > 0 && channel as usize <= DMX_SLOTS {
            self.dmx_state.lock()[(channel - 1) as usize] = value;
        }
    }

    /// Set entire DMX frame
    pub fn set_frame(&self, data: &DmxFrame) {
        *self.dmx_state.lock() = *data;
    }

    /// Get current channel value
    pub fn get_channel(&self, channel: u16) -> Option<u8> {
        if channel > 0 && channel as usize <= DMX_SLOTS {
            Some(self.dmx_state.lock()[(channel - 1) as usize])
        } else {
            None
        }
    }
}

#[async_trait]
impl Bridge for DmxBridge {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if *self.running.lock() {
            return Err(BridgeError::Other("Bridge already running".to_string()));
        }
        let interface = self.dmx_config.interface_type;
        let interval =
            frame_interval(interface, self.dmx_config.refresh_rate).map_err(BridgeError::Other)?;

        let port = self.dmx_config.port.clone();
        // Open now, so a wrong port or a missing interface fails the start.
        let output = open_output(interface, port.as_deref())
            .map_err(|e| BridgeError::ConnectionFailed(format!("DMX: {}", e)))?;
        info!(
            "DMX bridge started: {:?} on {}, universe {}",
            interface,
            port.as_deref().unwrap_or("(none)"),
            self.dmx_config.universe
        );

        let (tx, rx) = mpsc::channel(100);
        self.tx = Some(tx.clone());
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        self.stop = Some(stop_tx);

        let state = self.dmx_state.clone();
        let events = tx.clone();
        *self.running.lock() = true;
        self.output_thread = Some(
            std::thread::Builder::new()
                .name("clasp-dmx-output".into())
                .spawn(move || {
                    output_loop(
                        Some(output),
                        move || open_output(interface, port.as_deref()),
                        stop_rx,
                        state,
                        interval,
                        events,
                        REOPEN_AFTER,
                    )
                })
                .map_err(|e| BridgeError::Other(format!("DMX output thread: {}", e)))?,
        );

        let _ = tx.send(BridgeEvent::Connected).await;
        Ok(rx)
    }

    async fn stop(&mut self) -> Result<()> {
        *self.running.lock() = false;
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(DmxCommand::Stop);
        }
        if let Some(thread) = self.output_thread.take() {
            // At most one frame in flight; wait for it off the async runtime.
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
        self.tx = None;
        info!("DMX bridge stopped");
        Ok(())
    }

    async fn send(&self, message: Message) -> Result<()> {
        if let Message::Set(set) = &message {
            // Address: {namespace}/{universe}/{channel}. The namespace must
            // end at a '/', so /dmx0/7 is not /dmx/0/7.
            let namespace = self.dmx_config.namespace.trim_end_matches('/');
            let Some(rest) = set
                .address
                .strip_prefix(namespace)
                .and_then(|rest| rest.strip_prefix('/'))
            else {
                return Ok(());
            };
            let parts: Vec<&str> = rest.split('/').collect();
            if parts.len() != 2 {
                return Ok(());
            }
            let universe: u16 = parts[0]
                .parse()
                .map_err(|_| BridgeError::Mapping("Invalid universe".to_string()))?;
            if universe != self.dmx_config.universe {
                return Ok(());
            }
            let channel: u16 = parts[1]
                .parse()
                .map_err(|_| BridgeError::Mapping("Invalid channel".to_string()))?;
            // A level 0 to 255, as for Art-Net and sACN; other values set nothing.
            self.set_channel(channel, crate::mapping::dmx_level(&set.value));
        }

        Ok(())
    }

    fn is_running(&self) -> bool {
        *self.running.lock()
    }

    fn namespace(&self) -> &str {
        &self.dmx_config.namespace
    }
}

impl Drop for DmxBridge {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(DmxCommand::Stop);
        }
    }
}

#[cfg(test)]
#[path = "dmx_tests.rs"]
mod tests;

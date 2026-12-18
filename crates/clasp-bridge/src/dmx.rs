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
                    next_open = now + reopen_after;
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

    /// Serial ports a USB DMX interface may be on.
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
mod tests {
    use super::*;
    use clasp_core::{SetMessage, Value};

    #[derive(Debug, PartialEq)]
    enum LineOp {
        Break(bool),
        Write(Vec<u8>),
    }

    #[derive(Clone, Default)]
    struct RecordingLine(Arc<Mutex<Vec<LineOp>>>);

    impl DmxLine for RecordingLine {
        fn write_and_drain(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.0.lock().push(LineOp::Write(bytes.to_vec()));
            Ok(())
        }
        fn set_break(&mut self, on: bool) -> io::Result<()> {
            self.0.lock().push(LineOp::Break(on));
            Ok(())
        }
    }

    fn ramp() -> DmxFrame {
        let mut frame = [0u8; DMX_SLOTS];
        for (i, slot) in frame.iter_mut().enumerate() {
            *slot = i as u8;
        }
        frame
    }

    #[test]
    fn test_config_default() {
        let config = DmxBridgeConfig::default();
        assert_eq!(config.namespace, "/dmx");
        assert_eq!(config.universe, 0);
        assert_eq!(config.interface_type, DmxInterfaceType::Virtual);
    }

    #[test]
    fn interface_names() {
        assert_eq!(
            DmxInterfaceType::from_name("enttec-pro"),
            Some(DmxInterfaceType::EnttecPro)
        );
        assert_eq!(
            DmxInterfaceType::from_name("Open_DMX"),
            Some(DmxInterfaceType::EnttecOpen)
        );
        assert_eq!(
            DmxInterfaceType::from_name("ftdi"),
            Some(DmxInterfaceType::Ftdi)
        );
        assert_eq!(
            DmxInterfaceType::from_name("virtual"),
            Some(DmxInterfaceType::Virtual)
        );
        assert_eq!(DmxInterfaceType::from_name("artnet"), None);
    }

    #[test]
    fn an_enttec_pro_packet_carries_the_universe() {
        let frame = ramp();
        let packet = enttec_pro_packet(&frame);
        assert_eq!(packet.len(), 518);
        // start, label 6, length 513 little-endian, null start code
        assert_eq!(&packet[..5], &[0x7E, 0x06, 0x01, 0x02, 0x00]);
        assert_eq!(&packet[5..517], &frame[..]);
        assert_eq!(packet[517], 0xE7);
    }

    #[test]
    fn a_raw_line_gets_break_mark_then_the_frame() {
        let line = RecordingLine::default();
        let mut out = RawDmx(line.clone());
        let frame = ramp();
        out.send(&frame).unwrap();
        let ops = line.0.lock();
        let mut bytes = vec![0x00];
        bytes.extend_from_slice(&frame);
        assert_eq!(
            *ops,
            vec![
                LineOp::Break(true),
                LineOp::Break(false),
                LineOp::Write(bytes)
            ]
        );
    }

    #[test]
    fn an_enttec_pro_gets_no_break() {
        let line = RecordingLine::default();
        let mut out = EnttecPro(line.clone());
        out.send(&ramp()).unwrap();
        let ops = line.0.lock();
        assert_eq!(ops.len(), 1);
        assert!(matches!(&ops[0], LineOp::Write(p) if p.len() == 518));
    }

    #[test]
    fn a_usb_interface_needs_a_port() {
        assert!(open_output(DmxInterfaceType::EnttecPro, None).is_err());
        assert!(open_output(DmxInterfaceType::Ftdi, Some("")).is_err());
        assert!(open_output(
            DmxInterfaceType::EnttecOpen,
            Some("/dev/clasp-no-such-port")
        )
        .is_err());
        assert!(open_output(DmxInterfaceType::Virtual, None).is_ok());
    }

    /// Frames sent, shared with the test.
    type Sent = Arc<Mutex<Vec<DmxFrame>>>;

    struct RecordingOutput {
        sent: Sent,
        fail_after: Option<usize>,
    }

    impl DmxOutput for RecordingOutput {
        fn send(&mut self, frame: &DmxFrame) -> io::Result<()> {
            if let Some(n) = self.fail_after.as_mut() {
                if *n == 0 {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
                }
                *n -= 1;
            }
            self.sent.lock().push(*frame);
            Ok(())
        }
    }

    fn wait_until(check: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    #[test]
    fn the_loop_sends_the_current_universe_until_stopped() {
        let sent: Sent = Arc::default();
        let state = Arc::new(Mutex::new([0u8; DMX_SLOTS]));
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let (events, _rx) = mpsc::channel(10);
        let output = RecordingOutput {
            sent: sent.clone(),
            fail_after: None,
        };
        let loop_state = state.clone();
        let thread = std::thread::spawn(move || {
            output_loop(
                Some(Box::new(output)),
                || Err(io::Error::other("no reopen expected")),
                stop_rx,
                loop_state,
                Duration::from_millis(2),
                events,
                Duration::from_millis(5),
            )
        });
        assert!(wait_until(|| !sent.lock().is_empty()));
        state.lock()[9] = 200;
        assert!(wait_until(|| sent.lock().last().map(|f| f[9]) == Some(200)));
        stop_tx.send(DmxCommand::Stop).unwrap();
        thread.join().unwrap();
        let count = sent.lock().len();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(sent.lock().len(), count, "nothing sent after stop");
    }

    #[test]
    fn the_loop_reopens_a_port_that_failed() {
        let sent: Sent = Arc::default();
        let state = Arc::new(Mutex::new([7u8; DMX_SLOTS]));
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let (events, mut rx) = mpsc::channel(10);
        let first = RecordingOutput {
            sent: sent.clone(),
            fail_after: Some(2),
        };
        let opens: Arc<Mutex<Vec<Instant>>> = Arc::default();
        let (reopen_sent, reopen_count) = (sent.clone(), opens.clone());
        let thread = std::thread::spawn(move || {
            output_loop(
                Some(Box::new(first)),
                move || {
                    let mut attempts = reopen_count.lock();
                    attempts.push(Instant::now());
                    if attempts.len() < 3 {
                        return Err(io::Error::other("still unplugged"));
                    }
                    Ok(Box::new(RecordingOutput {
                        sent: reopen_sent.clone(),
                        fail_after: None,
                    }) as Box<dyn DmxOutput>)
                },
                stop_rx,
                state,
                Duration::from_millis(1),
                events,
                Duration::from_millis(20),
            )
        });
        assert!(wait_until(|| sent.lock().len() >= 6));
        stop_tx.send(DmxCommand::Stop).unwrap();
        thread.join().unwrap();
        let attempts = opens.lock();
        assert_eq!(attempts.len(), 3, "retried until the port came back");
        for pair in attempts.windows(2) {
            assert!(
                pair[1] - pair[0] >= Duration::from_millis(20),
                "reopen attempts are spaced, not one per frame"
            );
        }

        let mut kinds = Vec::new();
        while let Ok(event) = rx.try_recv() {
            kinds.push(match event {
                BridgeEvent::Error(_) => "error",
                BridgeEvent::Disconnected { .. } => "disconnected",
                BridgeEvent::Connected => "connected",
                BridgeEvent::ToClasp(_) => "message",
            });
        }
        assert_eq!(kinds, vec!["error", "disconnected", "connected"]);
    }

    fn set(address: &str, value: Value) -> Message {
        Message::Set(SetMessage {
            address: address.to_string(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    #[tokio::test]
    async fn sets_land_in_the_universe() {
        let mut bridge = DmxBridge::new(DmxBridgeConfig {
            universe: 2,
            ..Default::default()
        });
        let _events = bridge.start().await.unwrap();
        assert!(bridge.is_running());
        bridge.send(set("/dmx/2/1", Value::Int(255))).await.unwrap();
        bridge
            .send(set("/dmx/2/512", Value::Float(127.6)))
            .await
            .unwrap();
        bridge.send(set("/dmx/2/3", Value::Int(999))).await.unwrap();
        bridge.send(set("/dmx/1/4", Value::Int(9))).await.unwrap();
        bridge.send(set("/dmx/2/513", Value::Int(9))).await.unwrap();
        bridge.send(set("/other/2/5", Value::Int(9))).await.unwrap();
        assert_eq!(bridge.get_channel(1), Some(255));
        assert_eq!(bridge.get_channel(512), Some(128));
        assert_eq!(bridge.get_channel(3), Some(255));
        assert_eq!(bridge.get_channel(4), Some(0), "other universe");
        assert_eq!(bridge.get_channel(5), Some(0), "other namespace");
        assert_eq!(bridge.get_channel(513), None);
        bridge.stop().await.unwrap();
        assert!(!bridge.is_running());
    }

    #[tokio::test]
    async fn a_missing_interface_fails_the_start() {
        let mut bridge = DmxBridge::new(DmxBridgeConfig {
            port: Some("/dev/clasp-no-such-port".into()),
            interface_type: DmxInterfaceType::EnttecPro,
            ..Default::default()
        });
        assert!(bridge.start().await.is_err());
        assert!(!bridge.is_running());
    }

    /// A pseudo-terminal pair: the bridge writes to one end as it would to
    /// a USB serial port, and the test reads what arrives at the other.
    #[cfg(unix)]
    fn pty() -> (serialport::TTYPort, serialport::TTYPort) {
        use serialport::SerialPort;
        let (mut leader, mut follower) = serialport::TTYPort::pair().expect("pty");
        for end in [&mut leader, &mut follower] {
            end.set_timeout(Duration::from_secs(2)).unwrap();
        }
        (leader, follower)
    }

    /// Send `frame` on a thread: draining a pty waits until the other end
    /// has read the bytes.
    #[cfg(unix)]
    fn send_on_thread(
        mut out: Box<dyn DmxOutput>,
        frame: DmxFrame,
    ) -> std::thread::JoinHandle<io::Result<()>> {
        std::thread::spawn(move || out.send(&frame))
    }

    #[cfg(unix)]
    fn read_exact(port: &mut serialport::TTYPort, n: usize) -> Vec<u8> {
        use std::io::Read;
        let mut buf = vec![0; n];
        port.read_exact(&mut buf).unwrap();
        buf
    }

    #[cfg(unix)]
    #[test]
    fn a_serial_port_carries_the_enttec_pro_packet() {
        let (mut leader, follower) = pty();
        let frame = ramp();
        let sent = send_on_thread(Box::new(EnttecPro(SerialLine(Box::new(follower)))), frame);
        assert_eq!(read_exact(&mut leader, 518), enttec_pro_packet(&frame));
        sent.join().unwrap().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_serial_port_carries_the_raw_frame() {
        let (mut leader, follower) = pty();
        // Some systems refuse a break on a pty (real interfaces take it);
        // the line then fails before writing anything.
        use serialport::SerialPort;
        if let Err(e) = follower.set_break() {
            eprintln!("pty refused a break ({e}); bytes not checked");
            return;
        }
        follower.clear_break().unwrap();
        let frame = ramp();
        let sent = send_on_thread(Box::new(RawDmx(SerialLine(Box::new(follower)))), frame);
        let got = read_exact(&mut leader, DMX_SLOTS + 1);
        assert_eq!(got[0], 0x00, "null start code");
        assert_eq!(&got[1..], &frame[..]);
        sent.join().unwrap().unwrap();
    }

    /// `open_output` opens a port by path with the interface's settings.
    /// macOS sets the baud rate with an ioctl that ptys refuse, so this
    /// runs where ptys accept it (Linux).
    #[cfg(target_os = "linux")]
    #[test]
    fn an_enttec_pro_opened_by_path_gets_the_packet() {
        use serialport::SerialPort;
        let (mut leader, follower) = pty();
        let path = follower.name().expect("pty path");
        let out = open_output(DmxInterfaceType::EnttecPro, Some(&path)).unwrap();
        let frame = ramp();
        let sent = send_on_thread(out, frame);
        assert_eq!(read_exact(&mut leader, 518), enttec_pro_packet(&frame));
        sent.join().unwrap().unwrap();
    }

    #[test]
    fn a_raw_frame_takes_its_wire_time_even_if_the_flush_returns_early() {
        // RecordingLine returns from write_and_drain at once, like a driver
        // that reports the flush before the adapter has sent the bytes.
        let mut out = RawDmx(RecordingLine::default());
        let started = Instant::now();
        out.send(&ramp()).unwrap();
        assert!(started.elapsed() >= FRAME_WIRE_TIME + BREAK + MARK_AFTER_BREAK);
    }

    #[test]
    fn refresh_rates_are_checked_per_interface() {
        use DmxInterfaceType::*;
        // Hardware: 1 to 44 Hz.
        assert!(frame_interval(EnttecPro, 44.0).is_ok());
        assert!(frame_interval(EnttecOpen, 1.0).is_ok());
        assert!(frame_interval(EnttecPro, 50.0).is_err());
        assert!(frame_interval(Ftdi, 0.5).is_err());
        // Virtual takes any rate, as before USB output existed.
        assert_eq!(frame_interval(Virtual, 50.0), Ok(Duration::from_millis(20)));
        assert_eq!(frame_interval(Virtual, 0.5), Ok(Duration::from_secs(2)));
        assert_eq!(frame_interval(Virtual, 1e9), Ok(Duration::from_millis(1)));
        // Never a panic: zero, negative, non-finite and absurdly small rates.
        for rate in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-20] {
            for interface in [Virtual, EnttecPro] {
                assert!(frame_interval(interface, rate).is_err(), "{rate}");
            }
        }
    }

    #[tokio::test]
    async fn a_virtual_bridge_starts_at_any_rate_and_rejects_nonsense() {
        let start = |rate: f64| async move {
            let mut bridge = DmxBridge::new(DmxBridgeConfig {
                refresh_rate: rate,
                ..Default::default()
            });
            let started = bridge.start().await.map(|_| ());
            let _ = bridge.stop().await;
            started
        };
        assert!(start(60.0).await.is_ok());
        assert!(start(0.0).await.is_err());
        assert!(start(1e-20).await.is_err());
    }

    #[tokio::test]
    async fn the_namespace_ends_at_a_slash() {
        let mut bridge = DmxBridge::new(DmxBridgeConfig::default());
        let _events = bridge.start().await.unwrap();
        bridge.send(set("/dmx0/7", Value::Int(200))).await.unwrap();
        assert_eq!(bridge.get_channel(7), Some(0), "/dmx0/7 is not /dmx/0/7");
        bridge.send(set("/dmx/0/7", Value::Int(200))).await.unwrap();
        assert_eq!(bridge.get_channel(7), Some(200));
        // A value that is not a number sets 0, as in 4.5.0.
        bridge
            .send(set("/dmx/0/7", Value::String("x".into())))
            .await
            .unwrap();
        assert_eq!(bridge.get_channel(7), Some(0));
        // An integral float, as JavaScript sends, is the level itself.
        bridge
            .send(set("/dmx/0/8", Value::Float(2.0)))
            .await
            .unwrap();
        assert_eq!(bridge.get_channel(8), Some(2));
        bridge.stop().await.unwrap();
    }

    #[test]
    fn test_channel_operations() {
        let bridge = DmxBridge::new(DmxBridgeConfig::default());
        bridge.set_channel(1, 127);
        assert_eq!(bridge.get_channel(1), Some(127));
        assert_eq!(bridge.get_channel(0), None);
        assert_eq!(bridge.get_channel(513), None);
    }
}

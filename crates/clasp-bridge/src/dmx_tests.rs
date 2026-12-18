//! Tests for `dmx.rs`: frame timing, the output loop, ENTTEC packets and,
//! on Unix, real bytes through a pseudo-terminal.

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
fn send_on_thread(mut out: Box<dyn DmxOutput>, frame: DmxFrame) -> Sending {
    // The port comes back with the result, so it stays open until the test
    // has read the bytes: on Linux, closing one end of a pty early makes
    // the other end's read fail with EPIPE (seen on CI).
    std::thread::spawn(move || {
        let result = out.send(&frame);
        (result, out)
    })
}

#[cfg(unix)]
type Sending = std::thread::JoinHandle<(io::Result<()>, Box<dyn DmxOutput>)>;

/// The sender's result, once the bytes have been read and checked. On
/// Linux a pty's drain can report EPIPE after the other end has read
/// everything (seen on CI); a USB adapter does not, and the bytes were
/// already compared, so only that error is let through.
#[cfg(unix)]
fn drained(sent: Sending) {
    let (result, _port) = sent.join().expect("sender thread");
    match result {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
            eprintln!("pty drain reported {e} after the bytes arrived");
        }
        Err(e) => panic!("send failed: {e}"),
    }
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
    drained(sent);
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
    drained(sent);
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
    drained(sent);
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

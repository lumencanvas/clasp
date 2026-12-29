//! How the gateway is on the bus: a serial slcan adapter (or one behind a
//! TCP serial server), or a SocketCAN interface on Linux.

use std::time::Duration;

use super::dbc::FrameId;
use super::settings::{Interface, Settings};
use super::slcan::Slcan;

/// A classic CAN frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: FrameId,
    pub data: Vec<u8>,
    pub remote: bool,
}

/// What the bus or the adapter says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Frame(Frame),
    /// A command was taken.
    Ok,
    /// A command or frame was refused (bus off, or the channel closed).
    Refused,
    /// A frame went out.
    Sent,
}

pub enum Link {
    Slcan(Slcan),
    #[cfg(target_os = "linux")]
    Socket(socketcan::tokio::CanSocket),
}

impl Link {
    pub async fn open(settings: &Settings) -> Result<Link, String> {
        let timeout = settings.timeout;
        match &settings.interface {
            Interface::Serial(path) => {
                use tokio_serial::SerialPortBuilderExt;
                let port = tokio_serial::new(path, settings.serial_baud)
                    .timeout(timeout)
                    .open_native_async()
                    .map_err(|e| format!("{path}: {e}"))?;
                Ok(Link::Slcan(
                    Slcan::open(Box::new(port), settings.bitrate, settings.listen_only, timeout)
                        .await?,
                ))
            }
            Interface::Tcp(addr) => {
                let stream = tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr))
                    .await
                    .map_err(|_| format!("{addr} did not answer"))?
                    .map_err(|e| format!("{addr}: {e}"))?;
                stream.set_nodelay(true).ok();
                Ok(Link::Slcan(
                    Slcan::open(Box::new(stream), settings.bitrate, settings.listen_only, timeout)
                        .await?,
                ))
            }
            #[cfg(target_os = "linux")]
            Interface::Socket(name) => socketcan::tokio::CanSocket::open(name)
                .map(Link::Socket)
                .map_err(|e| format!("{name}: {e}")),
            #[cfg(not(target_os = "linux"))]
            Interface::Socket(name) => Err(format!(
                "{name}: SocketCAN is only on Linux; give a serial CAN adapter's port, or tcp://host:port for one behind a serial server"
            )),
        }
    }

    /// The next thing heard. Cancel safe.
    pub async fn recv(&mut self) -> Result<Heard, String> {
        match self {
            Link::Slcan(s) => s.recv().await,
            #[cfg(target_os = "linux")]
            Link::Socket(socket) => loop {
                use socketcan::embedded_can::Frame as _;
                let frame = socket.read_frame().await.map_err(|e| e.to_string())?;
                let id = match frame.id() {
                    socketcan::embedded_can::Id::Standard(id) => FrameId {
                        id: u32::from(id.as_raw()),
                        extended: false,
                    },
                    socketcan::embedded_can::Id::Extended(id) => FrameId {
                        id: id.as_raw(),
                        extended: true,
                    },
                };
                match frame {
                    socketcan::CanFrame::Data(_) => {
                        return Ok(Heard::Frame(Frame {
                            id,
                            data: frame.data().to_vec(),
                            remote: false,
                        }))
                    }
                    socketcan::CanFrame::Remote(_) => {
                        return Ok(Heard::Frame(Frame {
                            id,
                            data: vec![0; frame.dlc()],
                            remote: true,
                        }))
                    }
                    socketcan::CanFrame::Error(_) => continue,
                }
            },
        }
    }

    /// Sends a frame, and says whether an answer from the adapter (`Sent`
    /// or `Refused`) is to be waited for.
    pub async fn send(&mut self, frame: &Frame) -> Result<bool, String> {
        match self {
            Link::Slcan(s) => s.send(frame).await.map(|_| true),
            #[cfg(target_os = "linux")]
            Link::Socket(socket) => {
                use socketcan::embedded_can::Frame as _;
                let id: socketcan::embedded_can::Id = if frame.id.extended {
                    socketcan::embedded_can::ExtendedId::new(frame.id.id)
                        .ok_or("the identifier is more than 29 bits")?
                        .into()
                } else {
                    socketcan::embedded_can::StandardId::new(frame.id.id as u16)
                        .ok_or("the identifier is more than 11 bits")?
                        .into()
                };
                let frame = socketcan::CanFrame::new(id, &frame.data)
                    .ok_or("a frame holds at most 8 bytes")?;
                socket.write_frame(frame).await.map_err(|e| e.to_string())?;
                Ok(false)
            }
        }
    }
}

/// How long to wait for the adapter's answer to a frame.
pub const SENT_WAIT: Duration = Duration::from_millis(500);

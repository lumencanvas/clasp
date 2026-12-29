//! The slcan (Lawicel) protocol of serial CAN adapters such as CANable,
//! USBtin and CANUSB: ASCII lines ending in a carriage return, over a
//! serial port or a TCP serial server.
//!
//! `t1238DEADBEEF00112233` is a standard frame (id, length, data), `T` an
//! extended one with 8 hex digits of id, `r` and `R` remote frames. The
//! adapter answers a command with a carriage return, or BEL (0x07) when it
//! refuses it, and a sent frame with `z` (or `Z`).

use std::collections::VecDeque;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// The most a line may hold before its end.
const MOST_LINE: usize = 256;

use super::dbc::FrameId;
use super::link::{Frame, Heard};

/// Anything an adapter is reached through.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub struct Slcan {
    io: BufReader<Box<dyn Io>>,
    line: Vec<u8>,
    heard: VecDeque<Heard>,
}

/// The `S` command for a bit rate.
pub fn bitrate_code(bitrate: u32) -> Result<char, String> {
    Ok(match bitrate {
        10_000 => '0',
        20_000 => '1',
        50_000 => '2',
        100_000 => '3',
        125_000 => '4',
        250_000 => '5',
        500_000 => '6',
        800_000 => '7',
        1_000_000 => '8',
        other => {
            return Err(format!(
                "an slcan adapter runs at 10, 20, 50, 100, 125, 250, 500 or 800 kbit/s or 1 Mbit/s, not {other}"
            ))
        }
    })
}

impl Slcan {
    /// Closes the channel if it was open, sets the bit rate and opens it,
    /// listening only if asked.
    pub async fn open(
        io: Box<dyn Io>,
        bitrate: u32,
        listen_only: bool,
        timeout: Duration,
    ) -> Result<Slcan, String> {
        let code = bitrate_code(bitrate)?;
        let mut s = Slcan {
            io: BufReader::new(io),
            line: Vec::new(),
            heard: VecDeque::new(),
        };
        // Clear whatever was half typed, and close a channel left open (an
        // adapter refuses a bit rate while open; a refusal here is fine).
        s.write(b"\r\r\r").await?;
        s.command("C", timeout).await.ok();
        s.command(&format!("S{code}"), timeout)
            .await
            .map_err(|e| format!("setting the bit rate: {e}"))?;
        s.command(if listen_only { "L" } else { "O" }, timeout)
            .await
            .map_err(|e| format!("opening the channel: {e}"))?;
        Ok(s)
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        let io = self.io.get_mut();
        io.write_all(bytes)
            .await
            .map_err(|e| format!("the adapter: {e}"))?;
        io.flush().await.map_err(|e| format!("the adapter: {e}"))
    }

    /// Sends a command and waits for its answer, keeping frames heard
    /// meanwhile for `recv`.
    async fn command(&mut self, command: &str, timeout: Duration) -> Result<(), String> {
        self.write(format!("{command}\r").as_bytes()).await?;
        let mut frames = Vec::new();
        let answer = tokio::time::timeout(timeout, async {
            loop {
                while let Some(h) = self.heard.pop_front() {
                    match h {
                        Heard::Ok => return Ok(true),
                        Heard::Refused => return Ok(false),
                        frame @ Heard::Frame(_) => frames.push(frame),
                        Heard::Sent => {}
                    }
                }
                self.read_line().await?;
            }
        })
        .await;
        for frame in frames.into_iter().rev() {
            self.heard.push_front(frame);
        }
        match answer {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(format!("the adapter refused {command}")),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(format!("the adapter did not answer {command}")),
        }
    }

    /// What the adapter says next. Cancel safe: a line half read is kept.
    pub async fn recv(&mut self) -> Result<Heard, String> {
        loop {
            if let Some(h) = self.heard.pop_front() {
                return Ok(h);
            }
            self.read_line().await?;
        }
    }

    /// Reads up to the end of a line and queues what it says.
    async fn read_line(&mut self) -> Result<(), String> {
        // The longest line an adapter sends is a few dozen characters:
        // more without an end is noise, dropped, never held without bound.
        let room = (MOST_LINE - self.line.len()) as u64;
        let n = tokio::io::AsyncReadExt::take(&mut self.io, room)
            .read_until(b'\r', &mut self.line)
            .await
            .map_err(|e| format!("the adapter: {e}"))?;
        if n == 0 {
            return Err("the adapter closed the connection".into());
        }
        if !self.line.ends_with(b"\r") {
            if self.line.len() >= MOST_LINE {
                self.line.clear();
            }
            return Ok(());
        }
        let line = std::mem::take(&mut self.line);
        let mut text = &line[..line.len() - 1];
        // BEL refuses the command before it; it ends no line.
        while let Some(rest) = text.strip_prefix(b"\x07") {
            self.heard.push_back(Heard::Refused);
            text = rest;
        }
        if let Some(h) = parse(text) {
            self.heard.push_back(h);
        }
        Ok(())
    }

    /// Sends a frame; the adapter's `z` or BEL says whether it went.
    pub async fn send(&mut self, frame: &Frame) -> Result<(), String> {
        self.write(format(frame).as_bytes()).await
    }
}

/// A frame as an slcan line.
pub fn format(frame: &Frame) -> String {
    let mut out = String::with_capacity(32);
    let letter = match (frame.id.extended, frame.remote) {
        (false, false) => 't',
        (true, false) => 'T',
        (false, true) => 'r',
        (true, true) => 'R',
    };
    out.push(letter);
    if frame.id.extended {
        out.push_str(&format!("{:08X}", frame.id.id));
    } else {
        out.push_str(&format!("{:03X}", frame.id.id));
    }
    out.push_str(&format!("{:X}", frame.data.len()));
    if !frame.remote {
        for b in &frame.data {
            out.push_str(&format!("{b:02X}"));
        }
    }
    out.push('\r');
    out
}

/// What one line says, if anything the gateway uses.
pub fn parse(line: &[u8]) -> Option<Heard> {
    let text = std::str::from_utf8(line).ok()?.trim_start_matches('\n');
    let mut chars = text.chars();
    let (extended, remote) = match chars.next() {
        None => return Some(Heard::Ok),
        Some('t') => (false, false),
        Some('T') => (true, false),
        Some('r') => (false, true),
        Some('R') => (true, true),
        Some('z' | 'Z') => return Some(Heard::Sent),
        // A version, serial number, status flags: nothing to act on.
        Some(_) => return Some(Heard::Ok),
    };
    let rest = &text[1..];
    let id_len = if extended { 8 } else { 3 };
    let id = u32::from_str_radix(rest.get(..id_len)?, 16).ok()?;
    let len = usize::from_str_radix(rest.get(id_len..id_len + 1)?, 16).ok()?;
    if len > 8 {
        return None;
    }
    let mut data = Vec::with_capacity(len);
    if !remote {
        let hex = rest.get(id_len + 1..id_len + 1 + len * 2)?;
        for i in 0..len {
            data.push(u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?);
        }
    } else {
        data.resize(len, 0);
    }
    // Anything after the data is a timestamp, if the adapter adds them.
    Some(Heard::Frame(Frame {
        id: FrameId { id, extended },
        data,
        remote,
    }))
}

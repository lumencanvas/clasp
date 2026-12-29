//! The SDO client (CiA 301 section 7.2.4): reading an object of a node's
//! dictionary (upload) and writing one (download), expedited when it fits
//! in a frame and segmented when it does not. No I/O: the driver sends
//! the frames this gives and hands back the node's answers.

/// The COB-ID a node's SDO server answers on.
pub const fn answers(node: u8) -> u32 {
    0x580 + node as u32
}

/// The COB-ID a node's SDO server is asked on.
pub const fn asks(node: u8) -> u32 {
    0x600 + node as u32
}

/// The abort code for an object the node does not have.
pub const NO_OBJECT: u32 = 0x0602_0000;
/// The abort code for a subindex the object does not have.
pub const NO_SUBINDEX: u32 = 0x0609_0011;
/// The abort code for a server that stopped answering.
pub const TIMED_OUT: u32 = 0x0504_0000;
/// The abort code for an answer that makes no sense here.
const BAD_COMMAND: u32 = 0x0504_0001;
/// The abort code for a segment whose toggle bit did not alternate.
const BAD_TOGGLE: u32 = 0x0503_0000;

/// What comes of the node's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Send this to the node next.
    Send([u8; 8]),
    /// The object's bytes: the upload is done.
    Uploaded(Vec<u8>),
    /// The download is done.
    Downloaded,
    /// The transfer failed. `code` is the node's abort code, when it was
    /// the node that aborted; `abort` the code to send the node, when it
    /// is the client that gives up.
    Failed {
        why: String,
        code: Option<u32>,
        abort: Option<u32>,
    },
    /// Not an answer to this transfer, such as one that came too late.
    Ignore,
}

#[derive(Clone, Debug)]
enum State {
    UploadStart,
    Uploading {
        toggle: bool,
        data: Vec<u8>,
        size: Option<usize>,
    },
    DownloadStart,
    Downloading {
        toggle: bool,
        sent: usize,
    },
    Done,
}

/// One transfer to or from an object.
#[derive(Clone, Debug)]
pub struct Sdo {
    pub index: u16,
    pub sub: u8,
    state: State,
    data: Vec<u8>,
}

impl Sdo {
    /// A read of `index`.`sub`, and its first request.
    pub fn upload(index: u16, sub: u8) -> (Sdo, [u8; 8]) {
        let sdo = Sdo {
            index,
            sub,
            state: State::UploadStart,
            data: Vec::new(),
        };
        let first = sdo.initiate(0x40, [0; 4]);
        (sdo, first)
    }

    /// A write of `data` to `index`.`sub`, and its first request.
    pub fn download(index: u16, sub: u8, data: Vec<u8>) -> (Sdo, [u8; 8]) {
        let first = if !data.is_empty() && data.len() <= 4 {
            // Expedited, with the size: n is the bytes that hold no data.
            let n = (4 - data.len()) as u8;
            let mut d = [0u8; 4];
            d[..data.len()].copy_from_slice(&data);
            (0x23 | (n << 2), d)
        } else {
            (0x21, (data.len() as u32).to_le_bytes())
        };
        let sdo = Sdo {
            index,
            sub,
            state: State::DownloadStart,
            data,
        };
        let request = sdo.initiate(first.0, first.1);
        (sdo, request)
    }

    fn initiate(&self, command: u8, data: [u8; 4]) -> [u8; 8] {
        let [i0, i1] = self.index.to_le_bytes();
        [
            command, i0, i1, self.sub, data[0], data[1], data[2], data[3],
        ]
    }

    /// The abort request for this transfer, with `code`.
    pub fn abort(&self, code: u32) -> [u8; 8] {
        self.initiate(0x80, code.to_le_bytes())
    }

    fn names_this(&self, answer: &[u8]) -> bool {
        answer.len() >= 4
            && u16::from_le_bytes([answer[1], answer[2]]) == self.index
            && answer[3] == self.sub
    }

    fn fail(&mut self, why: impl Into<String>, abort: Option<u32>) -> Step {
        self.state = State::Done;
        Step::Failed {
            why: why.into(),
            code: None,
            abort,
        }
    }

    /// The node's answer, the 8 bytes of a frame on [`answers`].
    pub fn answer(&mut self, answer: &[u8]) -> Step {
        if answer.len() < 8 {
            return Step::Ignore;
        }
        let command = answer[0];
        if command == 0x80 {
            if !self.names_this(answer) || matches!(self.state, State::Done) {
                return Step::Ignore;
            }
            let code = u32::from_le_bytes([answer[4], answer[5], answer[6], answer[7]]);
            self.state = State::Done;
            return Step::Failed {
                why: abort_text(code),
                code: Some(code),
                abort: None,
            };
        }
        match std::mem::replace(&mut self.state, State::Done) {
            State::UploadStart => {
                if command & 0xE0 != 0x40 || !self.names_this(answer) {
                    self.state = State::UploadStart;
                    return Step::Ignore;
                }
                let expedited = command & 0x02 != 0;
                let sized = command & 0x01 != 0;
                if expedited {
                    let n = if sized {
                        usize::from((command >> 2) & 0x03)
                    } else {
                        0
                    };
                    return Step::Uploaded(answer[4..8 - n].to_vec());
                }
                let size = sized.then(|| {
                    u32::from_le_bytes([answer[4], answer[5], answer[6], answer[7]]) as usize
                });
                self.state = State::Uploading {
                    toggle: false,
                    data: Vec::with_capacity(size.unwrap_or(0).min(4096)),
                    size,
                };
                Step::Send([0x60, 0, 0, 0, 0, 0, 0, 0])
            }
            State::Uploading {
                toggle,
                mut data,
                size,
            } => {
                if command & 0xE0 != 0x00 {
                    return self.fail(
                        "the node's answer was not the next segment",
                        Some(BAD_COMMAND),
                    );
                }
                if (command & 0x10 != 0) != toggle {
                    return self.fail("a segment came twice or was missed", Some(BAD_TOGGLE));
                }
                let n = usize::from((command >> 1) & 0x07);
                data.extend_from_slice(&answer[1..8 - n]);
                if command & 0x01 != 0 {
                    if let Some(size) = size {
                        if data.len() != size {
                            return self.fail(
                                format!("the node said {size} bytes and sent {}", data.len()),
                                None,
                            );
                        }
                    }
                    return Step::Uploaded(data);
                }
                if data.len() > 65_536 {
                    return self.fail("the object is longer than 64 KiB", Some(BAD_COMMAND));
                }
                let toggle = !toggle;
                self.state = State::Uploading { toggle, data, size };
                Step::Send([0x60 | (u8::from(toggle) << 4), 0, 0, 0, 0, 0, 0, 0])
            }
            State::DownloadStart => {
                if command != 0x60 || !self.names_this(answer) {
                    self.state = State::DownloadStart;
                    return Step::Ignore;
                }
                if !self.data.is_empty() && self.data.len() <= 4 {
                    return Step::Downloaded;
                }
                self.segment(false, 0)
            }
            State::Downloading { toggle, sent } => {
                if command & 0xE0 != 0x20 {
                    return self.fail(
                        "the node's answer was not to the segment",
                        Some(BAD_COMMAND),
                    );
                }
                if (command & 0x10 != 0) != toggle {
                    return self.fail("the node answered a segment twice", Some(BAD_TOGGLE));
                }
                if sent >= self.data.len() {
                    return Step::Downloaded;
                }
                self.segment(!toggle, sent)
            }
            State::Done => Step::Ignore,
        }
    }

    /// The next segment of a download, from byte `from`.
    fn segment(&mut self, toggle: bool, from: usize) -> Step {
        let chunk = &self.data[from..(from + 7).min(self.data.len())];
        let last = from + chunk.len() >= self.data.len();
        let n = (7 - chunk.len()) as u8;
        let mut frame = [0u8; 8];
        frame[0] = (u8::from(toggle) << 4) | (n << 1) | u8::from(last);
        frame[1..1 + chunk.len()].copy_from_slice(chunk);
        self.state = State::Downloading {
            toggle,
            sent: from + chunk.len(),
        };
        Step::Send(frame)
    }
}

/// What an SDO abort code means (CiA 301 table 22).
pub fn abort_text(code: u32) -> String {
    let said = match code {
        0x0503_0000 => "a segment's toggle bit did not alternate",
        0x0504_0000 => "the transfer timed out",
        0x0504_0001 => "the node did not take the request",
        0x0504_0005 => "the node is out of memory",
        0x0601_0000 => "the object cannot be read or written that way",
        0x0601_0001 => "the object can only be written",
        0x0601_0002 => "the object is read only",
        0x0602_0000 => "the object does not exist",
        0x0604_0041 => "the object cannot be mapped to a PDO",
        0x0604_0042 => "the mapped objects would not fit the PDO",
        0x0604_0043 => "a parameter is incompatible",
        0x0604_0047 => "an internal incompatibility in the node",
        0x0606_0000 => "a hardware error",
        0x0607_0010 => "the value's size does not match the object's type",
        0x0607_0012 => "the value is longer than the object's type",
        0x0607_0013 => "the value is shorter than the object's type",
        0x0609_0011 => "the subindex does not exist",
        0x0609_0030 => "the value is not one the object takes",
        0x0609_0031 => "the value is too high",
        0x0609_0032 => "the value is too low",
        0x0609_0036 => "the maximum is less than the minimum",
        0x060A_0023 => "the node has no SDO connection free",
        0x0800_0000 => "a general error",
        0x0800_0020 => "the node cannot take or store the value now",
        0x0800_0021 => "the node cannot take the value: it is under local control",
        0x0800_0022 => "the node cannot take the value in the state it is in",
        0x0800_0023 => "the node has no object dictionary",
        0x0800_0024 => "no data is available",
        _ => return format!("the node aborted the transfer with code 0x{code:08X}"),
    };
    format!("{said} (abort 0x{code:08X})")
}

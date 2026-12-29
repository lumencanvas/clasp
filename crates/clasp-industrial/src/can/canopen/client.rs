//! The bus as the gateway uses it: the CAN link, with SDO transfers run
//! to their end. Frames heard during a transfer that are not its answers
//! (PDOs, heartbeats) are handed back to be read.

use std::time::Duration;
use tokio::time::Instant;

use super::super::link::{Frame, Heard, Link};
use super::nmt;
use super::sdo::{self, Sdo, Step};

/// Why a transfer failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The link is gone: connect again.
    Link(String),
    /// The node did not answer in time.
    Silent(String),
    /// The node says the object, or its subindex, does not exist.
    Missing(String),
    /// The node, or the adapter, refused it.
    Refused(String),
}

impl Fail {
    pub fn why(&self) -> &str {
        match self {
            Fail::Link(w) | Fail::Silent(w) | Fail::Missing(w) | Fail::Refused(w) => w,
        }
    }
}

pub struct Client {
    pub link: Link,
    pub timeout: Duration,
    /// Frames sent whose answer from the adapter has not come yet.
    owed: usize,
    /// The adapter refused a frame sent while no transfer ran (SYNC, an
    /// NMT command).
    pub refused: bool,
}

impl Client {
    pub fn new(link: Link, timeout: Duration) -> Client {
        Client {
            link,
            timeout,
            owed: 0,
            refused: false,
        }
    }

    pub async fn send(&mut self, frame: &Frame) -> Result<(), String> {
        if self.link.send(frame).await? {
            self.owed += 1;
        }
        Ok(())
    }

    /// The next frame heard, with the adapter's answers to frames sent
    /// taken off. `Err` only for the link. Cancel safe.
    pub async fn recv(&mut self) -> Result<Option<Frame>, String> {
        match self.link.recv().await? {
            Heard::Frame(f) => Ok(Some(f)),
            Heard::Sent => {
                self.owed = self.owed.saturating_sub(1);
                Ok(None)
            }
            Heard::Refused => {
                self.owed = self.owed.saturating_sub(1);
                self.refused = true;
                Ok(None)
            }
            Heard::Ok => Ok(None),
        }
    }

    /// Read `index`.`sub` of `node`.
    pub async fn upload(
        &mut self,
        node: u8,
        index: u16,
        sub: u8,
        side: &mut Vec<Frame>,
    ) -> Result<Vec<u8>, Fail> {
        let (sdo, first) = Sdo::upload(index, sub);
        self.transfer(node, sdo, first, side)
            .await
            .map(Option::unwrap_or_default)
    }

    /// Write `data` to `index`.`sub` of `node`.
    pub async fn download(
        &mut self,
        node: u8,
        index: u16,
        sub: u8,
        data: Vec<u8>,
        side: &mut Vec<Frame>,
    ) -> Result<(), Fail> {
        let (sdo, first) = Sdo::download(index, sub, data);
        self.transfer(node, sdo, first, side).await.map(|_| ())
    }

    /// Run `sdo` to its end: the uploaded bytes, or none for a download.
    async fn transfer(
        &mut self,
        node: u8,
        mut sdo: Sdo,
        first: [u8; 8],
        side: &mut Vec<Frame>,
    ) -> Result<Option<Vec<u8>>, Fail> {
        let answers = sdo::answers(node);
        self.send(&nmt::sdo_request(node, first))
            .await
            .map_err(Fail::Link)?;
        let mut deadline = Instant::now() + self.timeout;
        loop {
            let heard = match tokio::time::timeout_at(deadline, self.link.recv()).await {
                Err(_) => {
                    // Tell a node that is only slow that the client gave up.
                    let _ = self
                        .send(&nmt::sdo_request(node, sdo.abort(sdo::TIMED_OUT)))
                        .await;
                    return Err(Fail::Silent(format!("node {node} does not answer")));
                }
                Ok(heard) => heard.map_err(Fail::Link)?,
            };
            let frame = match heard {
                Heard::Frame(f) => f,
                Heard::Sent => {
                    self.owed = self.owed.saturating_sub(1);
                    continue;
                }
                Heard::Refused if self.owed > 1 => {
                    self.owed -= 1;
                    continue;
                }
                Heard::Refused => {
                    self.owed = 0;
                    return Err(Fail::Refused(
                        "the adapter did not send the request: the bus may be off".into(),
                    ));
                }
                Heard::Ok => continue,
            };
            if frame.id.extended || frame.id.id != answers || frame.remote {
                side.push(frame);
                continue;
            }
            match sdo.answer(&frame.data) {
                Step::Send(next) => {
                    self.send(&nmt::sdo_request(node, next))
                        .await
                        .map_err(Fail::Link)?;
                    deadline = Instant::now() + self.timeout;
                }
                Step::Uploaded(bytes) => return Ok(Some(bytes)),
                Step::Downloaded => return Ok(None),
                Step::Failed { why, code, abort } => {
                    if let Some(code) = abort {
                        let _ = self.send(&nmt::sdo_request(node, sdo.abort(code))).await;
                    }
                    return Err(match code {
                        Some(sdo::NO_OBJECT | sdo::NO_SUBINDEX) => Fail::Missing(why),
                        _ => Fail::Refused(why),
                    });
                }
                Step::Ignore => {}
            }
        }
    }
}

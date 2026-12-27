//! Many tags read in as few messages as they fit: Multiple Service
//! Packet.

use tokio::io::{AsyncRead, AsyncWrite};

use crate::cip::{self, service, Reply, MULTIPLE_OVERHEAD, OFFSET};
use crate::client::{finish, Client, MARGIN};
use crate::data::split_typed;
use crate::error::{Error, Status};
use crate::path::TagPath;
use crate::Value;

/// The bytes a reply is taken to need before the tag has been read: its
/// type and the widest atomic value.
const GUESS: usize = 2 + 8;
/// A reply's header and count.
const REPLY_OVERHEAD: usize = 4 + 2;

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    /// Read `tags`, packed into as few messages as fit the connection,
    /// each tag's value (or why it could not be read) in their order. An
    /// error of the whole call is one of the session: see
    /// [`Error::is_link`].
    ///
    /// A batch whose replies would not fit one message is read in halves;
    /// a tag too big for a batch is read on its own, fragment by fragment.
    /// A controller that takes no Multiple Service Packet is read one tag
    /// at a time.
    pub async fn read_many(
        &mut self,
        tags: &[TagPath],
    ) -> Result<Vec<Result<Value, Error>>, Error> {
        let mut out = Vec::with_capacity(tags.len());
        let budget = self.size().saturating_sub(MARGIN);
        let mut start = 0;
        while start < tags.len() {
            let end = self.fit(tags, start, budget);
            self.read_batch(&tags[start..end], &mut out).await?;
            start = end;
        }
        Ok(out)
    }

    /// The end of the batch from `start` that fits `budget`, both ways.
    fn fit(&self, tags: &[TagPath], start: usize, budget: usize) -> usize {
        let (mut ask, mut get) = (MULTIPLE_OVERHEAD, REPLY_OVERHEAD);
        let mut end = start;
        while let Some(tag) = tags.get(end) {
            let a = 2 + tag.segments().len() + 2 + OFFSET;
            let g = 4 + self.known.get(tag.segments()).map_or(GUESS, |k| k.1) + OFFSET;
            if end > start && (ask + a > budget || get + g > budget) {
                break;
            }
            ask += a;
            get += g;
            end += 1;
        }
        end
    }

    async fn read_batch(
        &mut self,
        tags: &[TagPath],
        out: &mut Vec<Result<Value, Error>>,
    ) -> Result<(), Error> {
        // Ranges still to read, last first: one whose replies come back
        // too big goes back as two halves.
        let mut todo = vec![(0, tags.len())];
        while let Some((from, to)) = todo.pop() {
            let part = &tags[from..to];
            if part.len() == 1 || !self.batches {
                for tag in part {
                    out.push(self.read_one(tag).await?);
                }
                continue;
            }
            let requests: Vec<Vec<u8>> = part
                .iter()
                .map(|t| cip::request(service::READ_TAG, t.segments(), &1u16.to_le_bytes()))
                .collect();
            let reply = self.call(&cip::multiple(&requests)).await?;
            let reply = Reply::to(&reply, service::MULTIPLE_SERVICE_PACKET)?;
            match reply.status.general {
                Status::SUCCESS | Status::EMBEDDED_SERVICE_ERROR => {}
                Status::REPLY_TOO_LARGE | Status::PARTIAL_TRANSFER => {
                    let mid = from + part.len() / 2;
                    todo.push((mid, to));
                    todo.push((from, mid));
                    continue;
                }
                general => {
                    // Not taken at all, or refused whole: one at a time,
                    // so each tag has its own answer.
                    if general == Status::SERVICE_NOT_SUPPORTED {
                        self.batches = false;
                    }
                    for tag in part {
                        out.push(self.read_one(tag).await?);
                    }
                    continue;
                }
            }
            let items = cip::unpack(reply.data)?;
            if items.len() != part.len() {
                return Err(Error::Protocol(format!(
                    "{} replies to {} requests",
                    items.len(),
                    part.len()
                )));
            }
            for (tag, item) in part.iter().zip(items) {
                let item = Reply::to(item, service::READ_TAG)?;
                match item.status.general {
                    Status::SUCCESS => {
                        let (ty, data) = split_typed(item.data).map_err(Error::Protocol)?;
                        self.learn(tag.segments(), ty, data.len());
                        out.push(finish(tag, ty, data));
                    }
                    // Too big to come whole in a batch.
                    Status::PARTIAL_TRANSFER => out.push(self.read_one(tag).await?),
                    _ => out.push(Err(Error::Rejected(item.status))),
                }
            }
        }
        Ok(())
    }

    /// One tag on its own: its refusal is its answer, a failure of the
    /// session is the call's.
    async fn read_one(&mut self, tag: &TagPath) -> Result<Result<Value, Error>, Error> {
        match self.read_tag(tag).await {
            Err(e) if e.is_link() => Err(e),
            answer => Ok(answer),
        }
    }
}

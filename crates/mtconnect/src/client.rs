//! An agent, over HTTP.

use std::time::Duration;

use crate::error::Error;
use crate::model::{parse_probe, Probe};
use crate::stream::Stream;
use crate::streams::{parse_streams, Streams};

/// The most observations one sample request asks for unless told.
pub const COUNT: u32 = 1000;

/// How long a streaming request may last: as long as the agent keeps
/// sending.
const FOREVER: Duration = Duration::from_secs(30 * 24 * 3600);

/// An MTConnect agent at a URL, such as `http://10.0.0.20:5000`, or one
/// device of it, `http://10.0.0.20:5000/VMC-3Axis`.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    timeout: Duration,
}

impl Client {
    /// An agent at `url`: `http://` is added when it has no scheme.
    pub fn new(url: &str, timeout: Duration) -> Result<Client, Error> {
        let url = url.trim().trim_end_matches('/');
        if url.is_empty() {
            return Err(Error::Http("no agent URL".into()));
        }
        let base = if url.contains("://") {
            url.to_string()
        } else {
            format!("http://{url}")
        };
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout)
            .build()
            .map_err(Error::from)?;
        Ok(Client {
            http,
            base,
            timeout,
        })
    }

    /// The agent's URL, as requests go to it.
    pub fn url(&self) -> &str {
        &self.base
    }

    /// The devices and their data items.
    pub async fn probe(&self) -> Result<Probe, Error> {
        parse_probe(&self.get("probe").await?)
    }

    /// The latest observation of every data item.
    pub async fn current(&self) -> Result<Streams, Error> {
        parse_streams(&self.get("current").await?)
    }

    /// At most `count` observations from sequence number `from`. An
    /// [`Error::out_of_range`] means the agent no longer holds `from`.
    pub async fn sample(&self, from: u64, count: u32) -> Result<Streams, Error> {
        parse_streams(
            &self
                .get(&format!("sample?from={from}&count={count}"))
                .await?,
        )
    }

    /// Observations from sequence number `from` as the agent sends them,
    /// at most `count` a document: what changed, at most every
    /// `interval`, and an empty document every `heartbeat` when nothing
    /// did. [`Error::NoStream`] when the agent answers with one document.
    /// The request lasts as long as the agent keeps sending; it ends when
    /// nothing comes for the longer of `interval` and `heartbeat`, plus
    /// the client's timeout.
    pub async fn stream(
        &self,
        from: u64,
        count: u32,
        interval: Duration,
        heartbeat: Duration,
    ) -> Result<Stream, Error> {
        let url = format!(
            "{}/sample?from={from}&count={count}&interval={}&heartbeat={}",
            self.base,
            interval.as_millis(),
            heartbeat.as_millis().max(1)
        );
        let sent = self
            .http
            .get(&url)
            .header("Accept", "application/xml")
            .timeout(FOREVER)
            .send();
        let response = tokio::time::timeout(self.timeout, sent)
            .await
            .map_err(|_| Error::Http(format!("{url}: no answer in time")))??;
        // Nothing comes sooner than the interval, even as a heartbeat.
        let quiet = interval.max(heartbeat) + self.timeout;
        tokio::time::timeout(quiet, Stream::of(response, &url, quiet))
            .await
            .map_err(|_| Error::Http(format!("{url}: no answer in time")))?
    }

    async fn get(&self, path: &str) -> Result<String, Error> {
        let response = self
            .http
            .get(format!("{}/{path}", self.base))
            .header("Accept", "application/xml")
            .send()
            .await?;
        let status = response.status();
        let body = text(response, crate::stream::MOST).await?;
        // An agent sends its error document with a 4xx status too: say
        // what it says.
        if !status.is_success() && !body.contains("MTConnectError") {
            return Err(Error::Http(format!("{}/{path}: HTTP {status}", self.base)));
        }
        Ok(body)
    }
}

/// The body of `response` as text, refused past `most` bytes: an agent, or
/// anything that answers in its place, cannot make the client hold more.
pub(crate) async fn text(mut response: reqwest::Response, most: usize) -> Result<String, Error> {
    if response.content_length().is_some_and(|n| n > most as u64) {
        return Err(Error::Document(format!(
            "an answer larger than {} MiB",
            most >> 20
        )));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > most {
            return Err(Error::Document(format!(
                "an answer larger than {} MiB",
                most >> 20
            )));
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| Error::Document("an answer that is not UTF-8".into()))
}

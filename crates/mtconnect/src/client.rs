//! An agent, over HTTP.

use std::time::Duration;

use crate::error::Error;
use crate::model::{parse_probe, Probe};
use crate::streams::{parse_streams, Streams};

/// The most observations one sample request asks for unless told.
pub const COUNT: u32 = 1000;

/// An MTConnect agent at a URL, such as `http://10.0.0.20:5000`, or one
/// device of it, `http://10.0.0.20:5000/VMC-3Axis`.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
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
        Ok(Client { http, base })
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

    async fn get(&self, path: &str) -> Result<String, Error> {
        let response = self
            .http
            .get(format!("{}/{path}", self.base))
            .header("Accept", "application/xml")
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;
        // An agent sends its error document with a 4xx status too: say
        // what it says.
        if !status.is_success() && !body.contains("MTConnectError") {
            return Err(Error::Http(format!("{}/{path}: HTTP {status}", self.base)));
        }
        Ok(body)
    }
}

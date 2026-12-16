//! One-off reads and writes against a router, for scripts that check
//! state across a cluster: `clasp-bench set` writes a param, and
//! `clasp-bench get --until` reads it from another router until it has
//! the value, which times how long the cluster took to converge.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use clasp_core::{GetMessage, Message, SetMessage, Value};
use serde::Serialize;

use crate::conn::{self, Hello, Target, Ws};

/// A command-line value: JSON (a number, string, bool, null or array),
/// or a bare string.
pub fn parse_value(text: &str) -> Value {
    fn from_json(json: serde_json::Value) -> Value {
        match json {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64().unwrap_or(0.0)),
            },
            serde_json::Value::String(s) => Value::String(s),
            serde_json::Value::Array(items) => {
                Value::Array(items.into_iter().map(from_json).collect())
            }
            serde_json::Value::Object(map) => {
                Value::Map(map.into_iter().map(|(k, v)| (k, from_json(v))).collect())
            }
        }
    }
    serde_json::from_str(text).map_or_else(|_| Value::String(text.to_string()), from_json)
}

async fn open(url: &str, token: Option<&str>, timeout: Duration) -> Result<Ws> {
    let target = Target::resolve(url, true).await?;
    let hello = Hello {
        token,
        name: "clasp-bench-probe".to_string(),
        acks: true,
        features: &["notfound"],
    };
    conn::connect(&target, None, hello, timeout).await
}

/// SET `address` to `value` and wait for the router's ACK.
pub async fn set(url: &str, token: Option<&str>, address: &str, value: Value) -> Result<()> {
    let timeout = Duration::from_secs(10);
    let mut ws = open(url, token, timeout).await?;
    let set = Message::Set(SetMessage {
        address: address.to_string(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    });
    conn::send(&mut ws, &set).await?;
    tokio::time::timeout(timeout, async {
        loop {
            match conn::recv(&mut ws).await? {
                Some(Message::Ack(_)) => return Ok(()),
                Some(Message::Error(e)) => bail!("SET refused ({}): {}", e.code, e.message),
                Some(other) => {
                    conn::answer(&mut ws, &other).await?;
                }
                None => bail!("closed before the ACK"),
            }
        }
    })
    .await
    .map_err(|_| anyhow!("no ACK in {timeout:?}"))?
}

/// The value of one GET: `None` if the router holds none.
async fn get_once(ws: &mut Ws, address: &str, id: u32) -> Result<Option<Value>> {
    let get = Message::Get(GetMessage {
        address: address.to_string(),
        correlation_id: Some(id),
    });
    conn::send(ws, &get).await?;
    loop {
        match conn::recv(ws).await? {
            Some(Message::Snapshot(s)) if s.correlation_id == Some(id) => {
                return Ok(s
                    .params
                    .into_iter()
                    .find(|p| p.address == address)
                    .map(|p| p.value));
            }
            Some(Message::Error(e)) if e.correlation_id == Some(id) => {
                if e.code == 201 {
                    return Ok(None);
                }
                bail!("GET refused ({}): {}", e.code, e.message);
            }
            Some(other) => {
                conn::answer(ws, &other).await?;
            }
            None => bail!("closed before the reply"),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Read {
    pub address: String,
    pub value: Option<serde_json::Value>,
    /// With `until`: whether the value came, and how long that took.
    pub matched: bool,
    pub waited_ms: u64,
    pub attempts: u32,
}

fn to_json(value: &Value) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}

/// GET `address`; with `until`, again every 100 ms (reconnecting when the
/// router is out of reach) until it has that value or `timeout` passes.
pub async fn get(
    url: &str,
    token: Option<&str>,
    address: &str,
    until: Option<Value>,
    timeout: Duration,
) -> Result<Read> {
    let started = Instant::now();
    let deadline = started + timeout;
    let mut ws = None;
    let mut attempts = 0;
    let mut last = None;
    loop {
        attempts += 1;
        let left = deadline.saturating_duration_since(Instant::now());
        let read = async {
            if ws.is_none() {
                ws = Some(open(url, token, left.min(Duration::from_secs(5))).await?);
            }
            let conn = ws.as_mut().expect("opened");
            tokio::time::timeout(
                left.min(Duration::from_secs(5)),
                get_once(conn, address, attempts),
            )
            .await
            .map_err(|_| anyhow!("no reply"))?
        };
        match read.await {
            Ok(value) => {
                let matched = until.is_none() || value == until;
                last = value;
                if matched {
                    return Ok(Read {
                        address: address.to_string(),
                        value: last.as_ref().map(to_json),
                        matched: true,
                        waited_ms: started.elapsed().as_millis() as u64,
                        attempts,
                    });
                }
            }
            Err(_) => ws = None,
        }
        if Instant::now() >= deadline {
            return Ok(Read {
                address: address.to_string(),
                value: last.as_ref().map(to_json),
                matched: false,
                waited_ms: started.elapsed().as_millis() as u64,
                attempts,
            });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_parse_as_json_or_bare_strings() {
        assert_eq!(parse_value("42"), Value::Int(42));
        assert_eq!(parse_value("1.5"), Value::Float(1.5));
        assert_eq!(parse_value("\"x\""), Value::String("x".into()));
        assert_eq!(parse_value("hello"), Value::String("hello".into()));
        assert_eq!(
            parse_value("[1,true]"),
            Value::Array(vec![Value::Int(1), Value::Bool(true)])
        );
    }
}

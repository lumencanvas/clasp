//! A small MTConnect agent in memory, to test against: it serves probe,
//! current and sample over HTTP from a buffer of observations, as an
//! agent does, and refuses a sample past either end of its buffer with
//! `OUT_OF_RANGE`. A sample with an `interval` is streamed, as
//! `multipart/x-mixed-replace`: what came since, at most every interval,
//! and an empty document every `heartbeat` (10 s) when nothing did.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::model::{Category, Device};
use crate::streams::Level;

struct Entry {
    id: String,
    sequence: u64,
    text: String,
    level: Option<Level>,
}

struct State {
    instance_id: u64,
    devices: Vec<Device>,
    buffer: Vec<Entry>,
    capacity: usize,
    next: u64,
    /// Streams are served: otherwise a sample with an interval gets one
    /// document, as from an agent that does not stream.
    streams: bool,
    /// Requests served.
    requests: usize,
}

impl State {
    fn push(&mut self, id: &str, text: &str, level: Option<Level>) {
        self.buffer.push(Entry {
            id: id.to_string(),
            sequence: self.next,
            text: text.to_string(),
            level,
        });
        self.next += 1;
        if self.buffer.len() > self.capacity {
            self.buffer.remove(0);
        }
    }

    fn first(&self) -> u64 {
        self.buffer.first().map_or(self.next, |e| e.sequence)
    }
}

/// An agent in memory, served until dropped.
pub struct Agent {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    task: JoinHandle<()>,
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Agent {
    /// Serve `devices` at `addr` (port 0 for any), every data item
    /// UNAVAILABLE until set, as an agent starts. `instance_id` is what a
    /// restarted agent changes.
    pub async fn bind(
        addr: &str,
        instance_id: u64,
        devices: Vec<Device>,
    ) -> std::io::Result<Agent> {
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let mut state = State {
            instance_id,
            devices,
            buffer: Vec::new(),
            capacity: 1024,
            next: 1,
            streams: true,
            requests: 0,
        };
        let items: Vec<(String, Category)> = state
            .devices
            .iter()
            .flat_map(|d| d.data_items.iter().map(|i| (i.id.clone(), i.category)))
            .collect();
        for (id, category) in items {
            let level = (category == Category::Condition).then_some(Level::Unavailable);
            state.push(&id, "UNAVAILABLE", level);
        }
        let state = Arc::new(Mutex::new(state));
        let shared = state.clone();
        let task = tokio::spawn(async move {
            // Gone with the agent, streams and all.
            let mut conns = Conns(Vec::new());
            while let Ok((stream, _)) = listener.accept().await {
                conns.0.retain(|c| !c.is_finished());
                conns.0.push(tokio::spawn(serve(stream, shared.clone())));
            }
        });
        Ok(Agent { addr, state, task })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Its URL, `http://host:port`.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Hold at most `capacity` observations, dropping the oldest.
    pub fn set_capacity(&self, capacity: usize) {
        let mut s = self.state.lock().unwrap();
        s.capacity = capacity.max(1);
        while s.buffer.len() > s.capacity {
            s.buffer.remove(0);
        }
    }

    /// A new observation of a sample or event, as its text: `12.5`,
    /// `ACTIVE`, `1 2 3`, `UNAVAILABLE`.
    pub fn set(&self, data_item_id: &str, text: &str) {
        self.state.lock().unwrap().push(data_item_id, text, None);
    }

    /// A new observation of a condition.
    pub fn set_condition(&self, data_item_id: &str, level: Level, text: &str) {
        self.state
            .lock()
            .unwrap()
            .push(data_item_id, text, Some(level));
    }

    /// The sequence number the next observation gets.
    pub fn next_sequence(&self) -> u64 {
        self.state.lock().unwrap().next
    }

    /// Stream a sample with an interval, as agents do (on until turned
    /// off), or answer it with one document.
    pub fn serve_streams(&self, on: bool) {
        self.state.lock().unwrap().streams = on;
    }

    /// How many requests it has been sent, a stream one.
    pub fn requests(&self) -> usize {
        self.state.lock().unwrap().requests
    }
}

/// The connections being served, closed when the agent goes.
struct Conns(Vec<JoinHandle<()>>);

impl Drop for Conns {
    fn drop(&mut self) {
        for c in &self.0 {
            c.abort();
        }
    }
}

async fn serve(mut stream: TcpStream, state: Arc<Mutex<State>>) {
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
        if request.len() > 16 * 1024 {
            return;
        }
    }
    state.lock().unwrap().requests += 1;
    let text = String::from_utf8_lossy(&request);
    let target = text.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let interval = arg(query, "interval");
    if path == "/sample" && interval.is_some() && state.lock().unwrap().streams {
        let heartbeat = arg(query, "heartbeat").unwrap_or(10_000);
        let from = arg(query, "from");
        let count = arg(query, "count").unwrap_or(100) as usize;
        let every = Duration::from_millis(interval.unwrap_or(0).max(10));
        return self::stream(stream, state, from, count, every, heartbeat).await;
    }
    let (status, body) = answer(target, &state.lock().unwrap());
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn arg(query: &str, name: &str) -> Option<u64> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .and_then(|(_, v)| v.parse::<u64>().ok())
}

/// What came since `from`, at most `count`, and the sequence after it; or
/// the error document of a `from` the buffer no longer holds.
fn since(s: &State, from: u64, count: usize) -> Result<(String, u64), String> {
    if from < s.first() || from > s.next {
        let why = format!("'from' must be from {} to {}", s.first(), s.next);
        return Err(error(s, "OUT_OF_RANGE", &why));
    }
    let entries: Vec<&Entry> = s
        .buffer
        .iter()
        .filter(|e| e.sequence >= from)
        .take(count)
        .collect();
    let next = entries.last().map_or(from, |e| e.sequence + 1);
    Ok((streams(s, &entries, next), next))
}

/// A streamed sample: a part at once, then one whenever something came,
/// looking every `every`, or a heartbeat.
async fn stream(
    mut socket: TcpStream,
    state: Arc<Mutex<State>>,
    from: Option<u64>,
    count: usize,
    every: Duration,
    heartbeat: u64,
) {
    const BOUNDARY: &str = "a8e12eced4fb871ac096a99bf9728425";
    let first = {
        let s = state.lock().unwrap();
        since(&s, from.unwrap_or(s.first()), count)
    };
    let (body, mut next) = match first {
        Ok(first) => first,
        Err(body) => {
            let head = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(body.as_bytes()).await;
            return;
        }
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace;boundary={BOUNDARY}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    );
    if socket.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let mut body = Some(body);
    let mut quiet = Duration::ZERO;
    loop {
        if let Some(document) = body.take() {
            let part = format!(
                "--{BOUNDARY}\r\nContent-type: text/xml\r\nContent-length: {}\r\n\r\n{document}\r\n",
                document.len()
            );
            let chunk = format!("{:x}\r\n{part}\r\n", part.len());
            if socket.write_all(chunk.as_bytes()).await.is_err() {
                return;
            }
            quiet = Duration::ZERO;
        }
        tokio::time::sleep(every).await;
        quiet += every;
        let came = since(&state.lock().unwrap(), next, count);
        match came {
            Ok((document, after)) if after > next => {
                next = after;
                body = Some(document);
            }
            Ok((document, _)) if quiet.as_millis() as u64 >= heartbeat => body = Some(document),
            Ok(_) => {}
            // Overrun: the agent says so and ends the stream.
            Err(document) => {
                let part = format!(
                    "--{BOUNDARY}\r\nContent-type: text/xml\r\nContent-length: {}\r\n\r\n{document}\r\n--{BOUNDARY}--\r\n",
                    document.len()
                );
                let chunk = format!("{:x}\r\n{part}\r\n0\r\n\r\n", part.len());
                let _ = socket.write_all(chunk.as_bytes()).await;
                return;
            }
        }
    }
}

fn answer(target: &str, s: &State) -> (&'static str, String) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let arg = |name: &str| arg(query, name);
    match path {
        "/probe" => ("200 OK", probe(s)),
        "/current" => {
            let mut latest: HashMap<&str, &Entry> = HashMap::new();
            for e in &s.buffer {
                latest.insert(&e.id, e);
            }
            let mut entries: Vec<&Entry> = latest.into_values().collect();
            entries.sort_by_key(|e| e.sequence);
            ("200 OK", streams(s, &entries, s.next))
        }
        "/sample" => {
            let from = arg("from").unwrap_or(s.first());
            let count = arg("count").unwrap_or(100) as usize;
            match since(s, from, count) {
                Ok((document, _)) => ("200 OK", document),
                Err(document) => ("400 Bad Request", document),
            }
        }
        _ => ("404 Not Found", error(s, "UNSUPPORTED", "no such request")),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn probe(s: &State) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<?xml version="1.0" encoding="UTF-8"?><MTConnectDevices xmlns="urn:mtconnect.org:MTConnectDevices:2.0"><Header creationTime="2026-01-01T00:00:00Z" sender="clasp-test" instanceId="{}" version="2.0.0" bufferSize="{}"/><Devices>"#,
        s.instance_id, s.capacity
    );
    for d in &s.devices {
        let tag = if d.agent { "Agent" } else { "Device" };
        let _ = write!(
            out,
            r#"<{tag} id="{}" name="{}" uuid="{}">"#,
            escape(&d.id),
            escape(&d.name),
            escape(d.uuid.as_deref().unwrap_or(&d.id))
        );
        // Items at the device itself first, then one component for each
        // path, nested as the path says.
        let mut paths: Vec<&Vec<String>> = Vec::new();
        for item in &d.data_items {
            if !paths.contains(&&item.path) {
                paths.push(&item.path);
            }
        }
        out.push_str(&data_items(d, &[]));
        let nested: Vec<&&Vec<String>> = paths.iter().filter(|p| !p.is_empty()).collect();
        if !nested.is_empty() {
            out.push_str("<Components>");
            for path in nested {
                for (depth, part) in path.iter().enumerate() {
                    let _ = write!(
                        out,
                        r#"<Component id="{}_{}" name="{}">"#,
                        escape(&d.id),
                        escape(&path[..=depth].join("_")),
                        escape(part)
                    );
                    if depth + 1 < path.len() {
                        out.push_str("<Components>");
                    }
                }
                out.push_str(&data_items(d, path));
                for depth in (0..path.len()).rev() {
                    if depth + 1 < path.len() {
                        out.push_str("</Components>");
                    }
                    out.push_str("</Component>");
                }
            }
            out.push_str("</Components>");
        }
        let _ = write!(out, "</{tag}>");
    }
    out.push_str("</Devices></MTConnectDevices>");
    out
}

fn data_items(d: &Device, path: &[String]) -> String {
    let mut out = String::new();
    let items: Vec<_> = d.data_items.iter().filter(|i| i.path == path).collect();
    if items.is_empty() {
        return out;
    }
    out.push_str("<DataItems>");
    for i in items {
        let category = match i.category {
            Category::Sample => "SAMPLE",
            Category::Event => "EVENT",
            Category::Condition => "CONDITION",
        };
        let _ = write!(
            out,
            r#"<DataItem category="{category}" id="{}" type="{}""#,
            escape(&i.id),
            escape(&i.kind)
        );
        for (attr, value) in [
            ("name", &i.name),
            ("subType", &i.sub_type),
            ("units", &i.units),
        ] {
            if let Some(v) = value {
                let _ = write!(out, r#" {attr}="{}""#, escape(v));
            }
        }
        if i.representation != "VALUE" {
            let _ = write!(out, r#" representation="{}""#, escape(&i.representation));
        }
        out.push_str("/>");
    }
    out.push_str("</DataItems>");
    out
}

/// A data item's type as its element is named: `PART_COUNT` is
/// `PartCount`.
fn element(kind: &str) -> String {
    kind.split('_')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase(),
                None => String::new(),
            }
        })
        .collect()
}

fn streams(s: &State, entries: &[&Entry], next: u64) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<?xml version="1.0" encoding="UTF-8"?><MTConnectStreams xmlns="urn:mtconnect.org:MTConnectStreams:2.0"><Header creationTime="2026-01-01T00:00:00Z" sender="clasp-test" instanceId="{}" version="2.0.0" bufferSize="{}" nextSequence="{next}" firstSequence="{}" lastSequence="{}"/><Streams>"#,
        s.instance_id,
        s.capacity,
        s.first(),
        s.next - 1
    );
    for d in &s.devices {
        let mine: Vec<(&&Entry, &crate::model::DataItem)> = entries
            .iter()
            .filter_map(|e| d.data_items.iter().find(|i| i.id == e.id).map(|i| (e, i)))
            .collect();
        if mine.is_empty() {
            continue;
        }
        let _ = write!(
            out,
            r#"<DeviceStream name="{}" uuid="{}"><ComponentStream component="Device" name="{}" componentId="{}">"#,
            escape(&d.name),
            escape(d.uuid.as_deref().unwrap_or(&d.id)),
            escape(&d.name),
            escape(&d.id)
        );
        for (group, category) in [
            ("Samples", Category::Sample),
            ("Events", Category::Event),
            ("Condition", Category::Condition),
        ] {
            let these: Vec<_> = mine
                .iter()
                .filter(|(_, i)| i.category == category)
                .collect();
            if these.is_empty() {
                continue;
            }
            let _ = write!(out, "<{group}>");
            for (e, i) in these {
                let tag = match e.level {
                    Some(level) => element(level.as_str()),
                    None if i.representation == "DATA_SET" => element(&i.kind) + "DataSet",
                    None => element(&i.kind),
                };
                let _ = write!(
                    out,
                    r#"<{tag} dataItemId="{}" timestamp="2026-01-01T00:00:00Z" sequence="{}""#,
                    escape(&i.id),
                    e.sequence
                );
                if let Some(name) = &i.name {
                    let _ = write!(out, r#" name="{}""#, escape(name));
                }
                if category == Category::Condition {
                    let _ = write!(out, r#" type="{}""#, escape(&i.kind));
                }
                if let Some(sub) = &i.sub_type {
                    let _ = write!(out, r#" subType="{}""#, escape(sub));
                }
                let body = if i.representation == "DATA_SET" && e.text != "UNAVAILABLE" {
                    e.text
                        .split_whitespace()
                        .filter_map(|kv| kv.split_once('='))
                        .map(|(k, v)| {
                            format!(r#"<Entry key="{}">{}</Entry>"#, escape(k), escape(v))
                        })
                        .collect()
                } else if e
                    .level
                    .is_some_and(|l| l != Level::Fault && l != Level::Warning)
                {
                    String::new()
                } else {
                    escape(&e.text)
                };
                let _ = write!(out, ">{body}</{tag}>");
            }
            let _ = write!(out, "</{group}>");
        }
        out.push_str("</ComponentStream></DeviceStream>");
    }
    out.push_str("</Streams></MTConnectStreams>");
    out
}

fn error(s: &State, code: &str, text: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><MTConnectError xmlns="urn:mtconnect.org:MTConnectError:2.0"><Header creationTime="2026-01-01T00:00:00Z" sender="clasp-test" instanceId="{}" version="2.0.0" bufferSize="{}"/><Errors><Error errorCode="{code}">{}</Error></Errors></MTConnectError>"#,
        s.instance_id,
        s.capacity,
        escape(text)
    )
}

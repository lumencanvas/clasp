//! Looking through a CANopen bus: the nodes on it, found by their
//! heartbeats and by asking each node id for its device type; and a
//! node's objects: its state and emergencies, its identity, and with its
//! EDS file every object of it, else the objects its PDOs carry.

use clasp_core::Value;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use tokio::time::Instant;

use super::super::link::{Frame, Link};
use super::client::{Client, Fail};
use super::sdo::{self, Sdo, Step};
use super::settings::Settings;
use super::source::node_id;
use super::value::{self, DataType};
use super::{learn, nmt};
use crate::browse::{Browsed, Found};

/// How long the bus is listened to for heartbeats before nodes are
/// asked.
const LISTEN: Duration = Duration::from_millis(1000);
/// How many node ids are asked at once: few enough for an adapter's
/// send queue.
const SCAN_BATCH: usize = 8;
/// How long a batch of node ids is given to answer.
const SCAN_WAIT: Duration = Duration::from_millis(100);
/// How long reading a node's objects may take, all told, before the
/// rest are listed without their values. A look must end within 30 s.
const READ_BUDGET: Duration = Duration::from_secs(15);

/// The objects every node has, or should: its identity.
const IDENTITY: &[(u16, u8, &str, DataType)] = &[
    (0x1000, 0, "Device type", DataType::Uint(32)),
    (0x1001, 0, "Error register", DataType::Uint(8)),
    (0x1008, 0, "Manufacturer device name", DataType::Text),
    (0x1009, 0, "Manufacturer hardware version", DataType::Text),
    (0x100A, 0, "Manufacturer software version", DataType::Text),
    (0x1017, 0, "Producer heartbeat time", DataType::Uint(16)),
    (0x1018, 1, "Vendor-ID", DataType::Uint(32)),
    (0x1018, 2, "Product code", DataType::Uint(32)),
    (0x1018, 3, "Revision number", DataType::Uint(32)),
    (0x1018, 4, "Serial number", DataType::Uint(32)),
];

pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let link = tokio::time::timeout(settings.link.timeout * 2, Link::open(&settings.link))
        .await
        .map_err(|_| format!("{} did not open", settings.describe()))??;
    let mut client = Client::new(link, settings.sdo_timeout);
    match at.map(str::trim).filter(|a| !a.is_empty()) {
        None => nodes(settings, &mut client).await,
        Some(at) => objects(settings, &mut client, node_id(at)?).await,
    }
}

/// The states heartbeats in `frames` say, by node.
fn note(frames: &[Frame], states: &mut BTreeMap<u8, u8>) {
    for f in frames {
        let node = (f.id.id & 0x7F) as u8;
        if !f.id.extended && !f.remote && f.id.id & !0x7F == nmt::HEARTBEAT && node > 0 {
            if let Some(&b) = f.data.first() {
                let state = if b & 0x7F == 0 { 0x7F } else { b & 0x7F };
                states.insert(node, state);
            }
        }
    }
}

/// Wait up to `wait` for frames, noting heartbeats.
async fn listen(
    client: &mut Client,
    wait: Duration,
    states: &mut BTreeMap<u8, u8>,
) -> Result<(), String> {
    let until = Instant::now() + wait;
    loop {
        match tokio::time::timeout_at(until, client.recv()).await {
            Err(_) => return Ok(()),
            Ok(Ok(Some(frame))) => note(&[frame], states),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => return Err(e),
        }
    }
}

fn word(bytes: &[u8]) -> u32 {
    let mut word = [0u8; 4];
    word[..bytes.len().min(4)].copy_from_slice(&bytes[..bytes.len().min(4)]);
    u32::from_le_bytes(word)
}

/// Ask each of `ids` for its device type, a batch at a time, each node
/// on its own SDO channel: the nodes that answered, with the type when
/// they gave it. A late answer to an earlier batch still counts.
async fn scan(
    client: &mut Client,
    ids: &[u8],
    wait: Duration,
    states: &mut BTreeMap<u8, u8>,
) -> Result<BTreeMap<u8, Option<u32>>, String> {
    let mut asked: HashMap<u8, Sdo> = HashMap::new();
    let mut answered = BTreeMap::new();
    for batch in ids.chunks(SCAN_BATCH) {
        for &id in batch {
            let (sdo, first) = Sdo::upload(0x1000, 0);
            client.send(&nmt::sdo_request(id, first)).await?;
            asked.insert(id, sdo);
        }
        let until = Instant::now() + wait;
        while batch.iter().any(|id| !answered.contains_key(id)) {
            let frame = match tokio::time::timeout_at(until, client.recv()).await {
                Err(_) => break,
                Ok(Err(e)) => return Err(e),
                Ok(Ok(None)) => continue,
                Ok(Ok(Some(frame))) => frame,
            };
            note(std::slice::from_ref(&frame), states);
            let id = frame.id.id.wrapping_sub(sdo::answers(0)) as u8;
            if frame.id.extended || frame.id.id != sdo::answers(id) || answered.contains_key(&id) {
                continue;
            }
            let Some(sdo) = asked.get_mut(&id) else {
                continue;
            };
            match sdo.answer(&frame.data) {
                Step::Uploaded(bytes) => {
                    answered.insert(id, Some(word(&bytes)));
                }
                Step::Failed { .. } => {
                    answered.insert(id, None);
                }
                Step::Send(_) => {
                    // A segmented answer, for four bytes: let it go.
                    client
                        .send(&nmt::sdo_request(id, sdo.abort(0x0504_0001)))
                        .await?;
                    answered.insert(id, None);
                }
                Step::Downloaded | Step::Ignore => {}
            }
        }
    }
    Ok(answered)
}

fn text_of(bytes: &[u8]) -> Option<String> {
    match value::decode(bytes, DataType::Text) {
        Ok(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

async fn nodes(settings: &Settings, client: &mut Client) -> Result<Browsed, String> {
    let mut states = BTreeMap::new();
    listen(client, LISTEN, &mut states).await?;
    let mut side = Vec::new();
    let ids: Vec<u8> = (1..=127).collect();
    let mut answered = scan(
        client,
        &ids,
        SCAN_WAIT.max(settings.sdo_timeout / 5),
        &mut states,
    )
    .await?;
    // A node heard but too slow for the scan is asked again, at the full
    // SDO timeout.
    let slow: Vec<u8> = states
        .keys()
        .filter(|n| !answered.contains_key(n))
        .copied()
        .collect();
    for id in slow {
        match client.upload(id, 0x1000, 0, &mut side).await {
            Ok(bytes) => {
                answered.insert(id, Some(word(&bytes)));
            }
            Err(Fail::Link(e)) => return Err(e),
            Err(_) => {
                answered.insert(id, None);
            }
        }
        note(&std::mem::take(&mut side), &mut states);
    }
    if answered.is_empty() {
        return Err(format!(
            "no node answered at {} kbit/s: check the bit rate (CANopen devices commonly ship at 125 kbit/s), the termination and that the nodes are powered",
            settings.link.bitrate / 1000
        ));
    }
    let mut found = Vec::new();
    for (&id, device_type) in &answered {
        let name = match client.upload(id, 0x1008, 0, &mut side).await {
            Ok(bytes) => text_of(&bytes),
            Err(Fail::Link(e)) => return Err(e),
            Err(_) => None,
        };
        let mut said = Vec::new();
        if let Some(state) = states.get(&id) {
            said.push(nmt::state_name(*state));
        }
        match device_type {
            Some(t) => said.push(profile(*t)),
            None => said.push("does not answer SDO".into()),
        }
        found.push(Found {
            source: id.to_string(),
            name: format!("Node {id}"),
            label: name.or_else(|| settings.eds.of(id).and_then(|d| d.product.clone())),
            class: "object",
            opens: true,
            data_type: None,
            kind: None,
            readable: false,
            writable: false,
            value: None,
            unit: None,
            range: None,
            description: Some(said.join(", ")),
        });
    }
    Ok(Browsed {
        at: String::new(),
        found,
        more: false,
    })
}

/// What a device type (object 1000) says the node is: its device
/// profile, in its low 16 bits.
fn profile(device_type: u32) -> String {
    let n = device_type & 0xFFFF;
    let what = match n {
        0 => return "a device of no standard profile".into(),
        401 => "I/O module",
        402 => "drive or motion controller",
        404 => "measuring device or closed-loop controller",
        406 => "encoder",
        408 => "hydraulic drive or valve",
        410 => "inclinometer",
        418 => "battery module",
        419 => "battery charger",
        _ => return format!("device profile CiA {n}"),
    };
    format!("{what} (CiA {n})")
}

fn variable(node: u8, source: String, label: &str, ty: Option<DataType>) -> Found {
    Found {
        source,
        name: format!("{node} {label}"),
        label: Some(label.to_string()),
        class: "variable",
        opens: false,
        data_type: ty.map(DataType::name),
        kind: ty.and_then(DataType::kind).map(|k| k.name()),
        readable: true,
        writable: false,
        value: None,
        unit: None,
        range: None,
        description: None,
    }
}

fn object_source(node: u8, index: u16, sub: u8) -> String {
    if sub == 0 {
        format!("{node} {index:04X}")
    } else {
        format!("{node} {index:04X}.{sub}")
    }
}

async fn objects(settings: &Settings, client: &mut Client, node: u8) -> Result<Browsed, String> {
    let started = Instant::now();
    let mut side = Vec::new();
    let mut states = BTreeMap::new();
    let mut found = Vec::new();
    let mut state = variable(node, format!("{node} state"), "NMT state", None);
    state.writable = true;
    state.description = Some(
        "The node's state, from its heartbeat; written, an NMT command: operational, stopped, pre-operational, reset".into(),
    );
    let mut emcy = variable(node, format!("{node} emcy"), "Emergency", None);
    emcy.description = Some(
        "The node's last emergency message: its error code, error register and the maker's bytes"
            .into(),
    );
    let mut identity = Vec::new();
    let mut heartbeat = None;
    for &(index, sub, label, ty) in IDENTITY {
        let mut f = variable(node, object_source(node, index, sub), label, Some(ty));
        match client.upload(node, index, sub, &mut side).await {
            Ok(bytes) => {
                f.value = value::decode(&bytes, ty).ok();
                if index == 0x1000 {
                    f.description = f
                        .value
                        .as_ref()
                        .and_then(Value::as_i64)
                        .map(|t| profile(t as u32));
                }
                if index == 0x1017 {
                    f.writable = true;
                    heartbeat = f.value.as_ref().and_then(Value::as_i64);
                }
            }
            Err(Fail::Link(e)) => return Err(e),
            Err(Fail::Silent(why)) if index == 0x1000 => {
                note(&side, &mut states);
                return Err(match states.get(&node) {
                    Some(0x04) => {
                        format!("node {node} is stopped, and a stopped node does not answer SDO")
                    }
                    _ => why,
                });
            }
            Err(Fail::Silent(why)) => return Err(why),
            Err(Fail::Missing(_)) => continue,
            Err(Fail::Refused(why)) => f.description = Some(why),
        }
        identity.push(f);
    }
    note(&std::mem::take(&mut side), &mut states);
    // The state comes with the next heartbeat.
    if !states.contains_key(&node) {
        if let Some(ms) = heartbeat.filter(|ms| *ms > 0) {
            let wait = Duration::from_millis(ms as u64 + 100).min(Duration::from_secs(3));
            listen(client, wait, &mut states).await?;
        }
    }
    state.value = states
        .get(&node)
        .map(|s| Value::String(nmt::state_name(*s)));
    found.push(state);
    found.push(emcy);
    found.append(&mut identity);
    let tpdos = learn::tpdos(client, node, &mut side)
        .await
        .map_err(|e| e.why().to_string())?;
    let mapped: Vec<(u16, u8, u8)> = tpdos
        .iter()
        .flat_map(|t| t.objects.iter().map(|m| (m.index, m.sub, m.bits)))
        .collect();
    match settings.eds.of(node) {
        Some(dict) => {
            for ((index, sub), entry) in dict.entries.range((0x2000, 0)..) {
                if *sub == 0 && entry.parent.is_some() {
                    continue;
                }
                let mut f = variable(
                    node,
                    object_source(node, *index, *sub),
                    &entry.full_name(),
                    entry.data_type,
                );
                f.readable = entry.read;
                f.writable = entry.write;
                if mapped.iter().any(|(i, s, _)| i == index && s == sub) {
                    f.description = Some(format!("{}, in a PDO the node sends", entry.full_name()));
                }
                found.push(f);
                if found.len() >= crate::browse::MOST_FOUND {
                    break;
                }
            }
        }
        None => {
            for &(index, sub, bits) in &mapped {
                let ty = DataType::by_bits(bits);
                let mut f = variable(
                    node,
                    object_source(node, index, sub),
                    &format!("Object {index:04X}.{sub}"),
                    Some(ty),
                );
                f.description = Some(format!("{bits} bits in a PDO the node sends"));
                found.push(f);
            }
            found.push(Found {
                class: "object",
                opens: false,
                description: Some(
                    "Without the node's EDS file only the objects its PDOs carry are listed: load the EDS file, or give any object as 5 2000.1".into(),
                ),
                ..variable(node, format!("{node} eds"), "Load the EDS file to see every object", None)
            });
        }
    }
    // Values for what can be read, as time allows.
    let mut cut = false;
    for f in found
        .iter_mut()
        .filter(|f| f.class == "variable" && f.value.is_none() && f.readable)
    {
        let Some((index, sub)) = object_of(&f.source) else {
            continue;
        };
        if index < 0x2000 {
            continue;
        }
        if started.elapsed() >= READ_BUDGET {
            cut = true;
            break;
        }
        let ty = f.data_type.as_deref().and_then(type_named);
        match client.upload(node, index, sub, &mut side).await {
            Ok(bytes) => {
                f.value = value::decode(&bytes, ty.unwrap_or(DataType::by_size(bytes.len()))).ok()
            }
            Err(Fail::Link(e)) => return Err(e),
            Err(Fail::Silent(why)) => return Err(why),
            Err(Fail::Missing(why) | Fail::Refused(why)) => {
                f.description = Some(why);
            }
        }
        side.clear();
    }
    if cut {
        found.push(Found {
            class: "object",
            opens: false,
            description: Some(format!(
                "Reading every object took over {} s: the rest are listed without their values",
                READ_BUDGET.as_secs()
            )),
            ..variable(
                node,
                format!("{node} more"),
                "Some values were not read",
                None,
            )
        });
    }
    let more = found.len() > crate::browse::MOST_FOUND;
    found.truncate(crate::browse::MOST_FOUND);
    Ok(Browsed {
        at: node.to_string(),
        found,
        more,
    })
}

/// The object a source found here names.
fn object_of(source: &str) -> Option<(u16, u8)> {
    let (_, object) = source.split_once(' ')?;
    let (index, sub) = object.split_once('.').unwrap_or((object, "0"));
    Some((u16::from_str_radix(index, 16).ok()?, sub.parse().ok()?))
}

/// The type a name from [`DataType::name`] is.
fn type_named(name: &str) -> Option<DataType> {
    Some(match name {
        "BOOLEAN" => DataType::Bool,
        "REAL32" => DataType::Real32,
        "REAL64" => DataType::Real64,
        "VISIBLE_STRING" => DataType::Text,
        "OCTET_STRING" => DataType::Bytes,
        _ => match (name.strip_prefix("INTEGER"), name.strip_prefix("UNSIGNED")) {
            (Some(bits), _) => DataType::Int(bits.parse().ok()?),
            (_, Some(bits)) => DataType::Uint(bits.parse().ok()?),
            _ => return None,
        },
    })
}

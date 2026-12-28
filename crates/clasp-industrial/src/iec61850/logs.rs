//! IEC 61850 logs: the entries an IED's log control blocks write, read
//! after the last one seen and sent as events, so what happened while the
//! gateway was away arrives with the time the IED gave it.
//!
//! Each block is read once connected for its log and the newest entry
//! (or, with `log_from` oldest, the oldest), then after the last entry
//! read at every poll of the first group. A block the IED does not have,
//! or that is not logging, is said once at its event address.

use clasp_core::Value;
use iec61850_kit::client::{Client, Lcb, LogEntry, LogPage};
use iec61850_kit::common::{EntryTime, Fc, TimeQuality, UtcTime};
use std::collections::HashMap;

use super::link::Conn;
use super::value::from_mms;
use crate::driver::DriverError;

/// The most pages one poll reads from a log: more wait for the next.
const MOST_PAGES: usize = 8;

/// One log control block, followed.
#[derive(Clone, Debug)]
pub(super) struct Followed {
    /// Its MMS name, `IED1LD0/LLN0$LG$lcb01`.
    pub lcb: String,
    /// Where its entries go, under the namespace: `_log/lcb01`.
    pub address: String,
    /// The log it writes into, as its `LogRef` says.
    log: Option<String>,
    /// The entry last read and its time; none before the first.
    after: Option<(Vec<u8>, EntryTime)>,
    /// Whether where to start has been settled.
    started: bool,
    /// What was last said about it, so it is said once.
    said: Option<String>,
}

impl Followed {
    /// Read the block again at the next read, keeping where it was left:
    /// after a reconnect.
    pub fn again(&mut self) {
        self.started = false;
    }

    pub fn new(lcb: &str) -> Followed {
        let name = lcb.rsplit('$').next().unwrap_or(lcb).to_lowercase();
        Followed {
            lcb: lcb.to_string(),
            address: format!("_log/{name}"),
            log: None,
            after: None,
            started: false,
            said: None,
        }
    }
}

/// What a read of the logs found: entries as events, and how many.
#[derive(Debug, Default)]
pub(super) struct Read {
    pub events: Vec<(String, Value)>,
    pub entries: u64,
}

/// Read each of `followed` after its last entry, on the IED's thread. A
/// lost association is an error; anything else is said at the block's
/// address and the block tried again next time.
pub(super) fn read(
    conn: &mut Conn,
    followed: &mut [Followed],
    from_oldest: bool,
) -> Result<Read, DriverError> {
    let mut read = Read::default();
    for f in followed.iter_mut() {
        match follow(conn, f, from_oldest, &mut read) {
            Ok(()) => f.said = None,
            Err(DriverError::Link(why)) => return Err(DriverError::Link(why)),
            Err(DriverError::Device(why)) => {
                if f.said.as_deref() != Some(why.as_str()) {
                    let mut m = HashMap::new();
                    m.insert("error".to_string(), Value::String(why.clone()));
                    read.events.push((f.address.clone(), Value::Map(m)));
                    f.said = Some(why);
                }
            }
        }
    }
    Ok(read)
}

fn follow(
    conn: &mut Conn,
    f: &mut Followed,
    from_oldest: bool,
    read: &mut Read,
) -> Result<(), DriverError> {
    if !f.started {
        let lcb = f.lcb.clone();
        let block: Lcb = conn.call(move |c| c.read_lcb(&lcb, Fc::LG))?;
        if !block.log_ena {
            return Err(DriverError::Device(format!(
                "{} is not logging: its LogEna is off in the IED's configuration",
                f.lcb
            )));
        }
        let Some(log) = block.log_ref.clone().filter(|l| !l.is_empty()) else {
            return Err(DriverError::Device(format!(
                "{} names no log (LogRef)",
                f.lcb
            )));
        };
        f.log = Some(log);
        // Where a reconnect left off stays; the first time, the newest
        // entry (only what is logged from now), or before the oldest.
        if f.after.is_none() && !from_oldest {
            f.after = block.new_entry.clone().zip(block.new_entry_time);
        }
        f.started = true;
    }
    let log = f.log.clone().unwrap_or_default();
    for _ in 0..MOST_PAGES {
        let page = page(conn, &log, f.after.as_ref())?;
        for entry in &page.entries {
            if f.after
                .as_ref()
                .is_some_and(|(id, _)| *id == entry.entry_id)
            {
                continue;
            }
            read.events.push((f.address.clone(), event(entry)));
            read.entries += 1;
            f.after = Some(entry.resume_point());
        }
        if !page.more_follows || page.entries.is_empty() {
            break;
        }
    }
    Ok(())
}

/// The entries after `after`, or the whole log from its start. An entry
/// the IED no longer has (its log went round) is read past by its time.
fn page(
    conn: &mut Conn,
    log: &str,
    after: Option<&(Vec<u8>, EntryTime)>,
) -> Result<LogPage, DriverError> {
    let start = EntryTime::from_unix_millis(0);
    let Some((id, at)) = after.cloned() else {
        let log = log.to_string();
        return conn.call(move |c| c.query_log_by_time(&log, start, None));
    };
    let by_entry = {
        let log = log.to_string();
        let id = id.clone();
        conn.call(move |c: &mut Client| c.query_log_after_entry(&log, &id, at))
    };
    match by_entry {
        Err(DriverError::Device(_)) => {
            let log = log.to_string();
            let mut page = conn.call(move |c| c.query_log_by_time(&log, at, None))?;
            page.entries
                .retain(|e| e.occurred.to_unix_millis() > at.to_unix_millis() || e.entry_id != id);
            Ok(page)
        }
        other => other,
    }
}

/// An entry as the event sent: when, why, what it recorded.
fn event(entry: &LogEntry) -> Value {
    let mut m = HashMap::new();
    m.insert("time".to_string(), Value::String(time(entry.occurred)));
    let values = entry
        .variables
        .iter()
        .map(|(reference, v)| (reference.clone(), from_mms(v, None).unwrap_or(Value::Null)))
        .collect();
    m.insert("values".to_string(), Value::Map(values));
    if let Some(reason) = entry.reason {
        let why: Vec<Value> = [
            (reason.data_change(), "data-change"),
            (reason.quality_change(), "quality-change"),
            (reason.data_update(), "data-update"),
            (reason.integrity(), "integrity"),
            (reason.general_interrogation(), "general-interrogation"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| Value::String(name.into()))
        .collect();
        m.insert("reason".to_string(), Value::Array(why));
    }
    if let Some(text) = &entry.annotation {
        m.insert("annotation".to_string(), Value::String(text.clone()));
    }
    Value::Map(m)
}

/// An entry's time as RFC 3339 text, as the gateway gives every time.
fn time(at: EntryTime) -> String {
    let ms = at.to_unix_millis();
    let utc = UtcTime::from_unix_nanos(ms * 1_000_000, TimeQuality::SYNCHRONIZED).to_string();
    let seconds = utc.split('.').next().unwrap_or_default();
    format!("{seconds}.{:03}Z", ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_its_time_reason_and_values() {
        let entry = LogEntry {
            entry_id: vec![0, 0, 0, 0, 0, 0, 0, 7],
            occurred: EntryTime::from_unix_millis(1_798_000_000_123),
            variables: vec![(
                "BAY1LD0/XCBR1$ST$Pos$stVal".into(),
                iec61850_kit::proto::data::Value::Boolean(true),
            )],
            reason: Some(iec61850_kit::client::ReasonCode::NONE.with_data_change(true)),
            annotation: None,
        };
        let Value::Map(m) = event(&entry) else {
            panic!("a map")
        };
        assert_eq!(m["time"], Value::String("2026-12-23T04:26:40.123Z".into()));
        assert_eq!(
            m["reason"],
            Value::Array(vec![Value::String("data-change".into())])
        );
        let Value::Map(values) = &m["values"] else {
            panic!("values")
        };
        assert_eq!(values["BAY1LD0/XCBR1$ST$Pos$stVal"], Value::Bool(true));
        assert_eq!(
            Followed::new("BAY1LD0/LLN0$LG$lcbEvents").address,
            "_log/lcbevents"
        );
    }
}

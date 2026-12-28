//! Looking through a bus: the meters the points already name and a search
//! for the rest by secondary address, then a meter's records, read once,
//! each with the source a point of it takes.

use serde_json::Value as Json;
use std::collections::HashSet;
use std::time::Duration;

use super::link::{transfer, Bus};
use super::records::{Telegrams, Val};
use super::settings::Settings;
use super::source::{self, Meter, Source, What};
use super::value;
use super::Planned;
use crate::browse::{Browsed, Found};

/// The folder whose look searches the bus; `search 412` goes on from the
/// digits a search stopped at.
const SEARCH: &str = "search";

/// How long one look searches for. A host gives a look 30 s, connecting
/// and the last exchange included; a search of a big bus takes minutes,
/// so it goes in steps.
const SEARCH_STEP: Duration = Duration::from_secs(20);

/// Look at `at`: the bus's top (`None`), the search, or a meter.
pub async fn browse(
    settings: &Settings,
    options: &Json,
    at: Option<&str>,
) -> Result<Browsed, String> {
    let at = at.map(str::trim).filter(|a| !a.is_empty());
    match at {
        None => Ok(top(options)),
        Some(at) if at == SEARCH || at.starts_with("search ") => {
            search(settings, search_from(at)?).await
        }
        Some(meter) => meter_records(settings, Meter::parse(meter)?).await,
    }
}

/// A port's error, with what to try: an M-Bus has one master, and a
/// gateway that is running is it, so a look may find the port taken or
/// the gateway closing the connection.
fn held(e: String) -> String {
    format!("{e}. A bus has one master: if an M-Bus bridge is running on it, stop it to look")
}

/// The digits `search 412` goes on from; none for `search`.
fn search_from(at: &str) -> Result<Vec<u8>, String> {
    let digits = at[SEARCH.len()..].trim();
    if digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "{at:?}: a search goes on from up to 8 digits, as in search 412"
        ));
    }
    Ok(digits.bytes().map(|b| b - b'0').collect())
}

fn object(source: String, label: String, description: Option<String>) -> Found {
    Found {
        name: source.clone(),
        source,
        label: Some(label),
        class: "object",
        opens: true,
        data_type: None,
        kind: None,
        readable: false,
        writable: false,
        value: None,
        unit: None,
        range: None,
        description,
    }
}

/// The search, and the meters the device's points name.
fn top(options: &Json) -> Browsed {
    let mut found = vec![Found {
        source: SEARCH.into(),
        name: "Search the bus".into(),
        label: Some("Search the bus".into()),
        class: "folder",
        opens: true,
        data_type: None,
        kind: None,
        readable: false,
        writable: false,
        value: None,
        unit: None,
        range: None,
        description: Some(
            "Finds every meter by the identification number printed on it. A big bus takes minutes: the search goes in steps of about 20 s, each with a Search on to go further".into(),
        ),
    }];
    let mut seen = HashSet::new();
    let points = options.get("points").and_then(Json::as_array);
    for point in points.into_iter().flatten() {
        let Some(Ok(source)) = point
            .get("source")
            .and_then(Json::as_str)
            .map(Source::parse)
        else {
            continue;
        };
        if seen.insert(source.meter) {
            let label = match source.meter {
                Meter::Primary(a) => format!("Meter at primary address {a}"),
                Meter::Secondary(id) => format!("Meter {id:08}"),
            };
            found.push(object(source.meter.to_string(), label, None));
        }
    }
    if !seen.contains(&Meter::Primary(254)) {
        found.push(object(
            "254".into(),
            "The only meter on the bus".into(),
            Some("Address 254 reaches any meter: use it with one meter on the bus".into()),
        ));
    }
    Browsed {
        at: String::new(),
        found,
        more: false,
    }
}

async fn search(settings: &Settings, from: Vec<u8>) -> Result<Browsed, String> {
    let mut bus = Bus::open(settings).await.map_err(held)?;
    // The last exchange can be a whole telegram, slow at 300 baud.
    let step = SEARCH_STEP
        .saturating_sub(transfer(512, settings.baud))
        .max(Duration::from_secs(3));
    let searched = bus.search(&from, step).await.map_err(held)?;
    drop(bus);
    let nothing = searched.meters.is_empty() && searched.ambiguous.is_empty();
    if nothing && from.is_empty() && searched.stopped_at.is_none() {
        return Err(
            "no meter answered: check the converter's power and wiring and the baud rate".into(),
        );
    }
    let mut found = Vec::new();
    for meter in &searched.meters {
        let Some(id) = meter.id_number() else {
            continue;
        };
        found.push(object(
            format!("{id:08}"),
            format!(
                "{id:08} {} {} v{}",
                meter.manufacturer, meter.medium, meter.version
            ),
            None,
        ));
    }
    for id in &searched.ambiguous {
        found.push(Found {
            opens: false,
            ..object(
                id.to_string(),
                format!("Several meters are {id}"),
                Some(
                    "They share an identification number: give each a primary address and use that"
                        .into(),
                ),
            )
        });
    }
    if let Some(at) = &searched.stopped_at {
        let digits: String = at.iter().map(|d| char::from(b'0' + d)).collect();
        found.push(Found {
            class: "folder",
            ..object(
                format!("{SEARCH} {digits}"),
                "Search on".into(),
                Some(format!(
                    "The search went as far as numbers starting {digits}: open this for the next step. {}",
                    if nothing { "It found no meter in this one" } else { "The meters above are those this step found" }
                )),
            )
        });
    } else if !searched.complete {
        found.push(Found {
            opens: false,
            ..object(
                SEARCH.into(),
                "The search stopped early".into(),
                Some("The line kept answering as if many meters collided: check for noise or a device that babbles".into()),
            )
        });
    } else if nothing {
        found.push(Found {
            opens: false,
            ..object(
                format!("{SEARCH} done"),
                "No more meters".into(),
                Some("The search covered the rest of the bus".into()),
            )
        });
    }
    let at = if from.is_empty() {
        SEARCH.to_string()
    } else {
        let digits: String = from.iter().map(|d| char::from(b'0' + d)).collect();
        format!("{SEARCH} {digits}")
    };
    Ok(Browsed {
        at,
        found,
        more: false,
    })
}

async fn meter_records(settings: &Settings, meter: Meter) -> Result<Browsed, String> {
    let mut bus = Bus::open(settings).await.map_err(held)?;
    let read = bus.readout(meter.target()).await.map_err(held)?;
    if read.frames.is_empty() {
        return Err(format!("meter {meter}: {}", read.outcome));
    }
    drop(bus);
    let telegrams = Telegrams::from_frames(&read.frames);
    let mut found = Vec::new();
    let variable = |source: String, value, unit, description| Found {
        name: source.clone(),
        source,
        label: None,
        class: "variable",
        opens: false,
        data_type: None,
        kind: None,
        readable: true,
        writable: false,
        value,
        unit,
        range: None,
        description,
    };
    found.push(variable(
        format!("{meter} meter"),
        telegrams.meter_value(),
        None,
        Some("Who the meter is: identification number, manufacturer, medium".into()),
    ));
    found.push(variable(
        format!("{meter} status"),
        telegrams.status_value(),
        None,
        telegrams.trouble().map(str::to_string),
    ));
    let mut named = HashSet::new();
    for (n, rec) in telegrams.records.iter().enumerate() {
        let by_words = named.insert(rec.key.clone()) && source::quantity(&rec.key).is_some();
        let source = if by_words {
            format!("{meter} {}", rec.key)
        } else {
            format!("{meter} record {n}")
        };
        let planned = Planned {
            source: Source::parse(&source)?,
            kind: None,
            unit: None,
        };
        let unit = match (planned.source.dim(), &rec.value) {
            (Some(dim), _) => Some(dim.unit().to_string()),
            (None, Val::Number { unit, .. }) => unit.clone(),
            (None, _) => None,
        };
        let (value, said) = match value(&planned, rec) {
            Ok(v) => (Some(v), None),
            Err(why) => (None, Some(why)),
        };
        let description = match (&planned.source.what, said) {
            (What::Index(_), None) => Some(rec.key.clone()),
            (What::Index(_), Some(why)) => Some(format!("{}: {why}", rec.key)),
            (_, said) => said,
        };
        found.push(variable(source, value, unit, description));
    }
    if let Some(cut) = &telegrams.cut {
        found.push(Found {
            opens: false,
            ..object(
                format!("{meter} record {}", telegrams.records.len()),
                "Some records did not come".into(),
                Some(cut.clone()),
            )
        });
    }
    Ok(Browsed {
        at: meter.to_string(),
        found,
        more: false,
    })
}

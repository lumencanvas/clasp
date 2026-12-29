//! ChirpStack v4: the LoRaWAN devices of its applications.
//!
//! Each `up` event on `application/<id>/device/<dev_eui>/event/up` gives
//! the device's decoded payload (`object`, when its device profile has a
//! codec): each field a point at
//! `<namespace>/<application>/<device>/<field>`, by the names ChirpStack
//! shows. Beside them, under `lorawan/`, the radio's view: rssi and snr at
//! the best gateway, frame counter, port, the bytes, and when. A `status`
//! event adds `lorawan/battery` and `lorawan/margin`.
//!
//! A write of `lorawan/downlink` is queued as a downlink
//! (`.../command/down`). ChirpStack's MQTT integration must send JSON
//! (`json = true` under `[integration.mqtt]`, its default).

use clasp_core::Value;
use serde_json::{json, Value as Json};
use std::collections::HashMap;
use std::time::Instant;

use super::json::{parse, text};
use super::lorawan::{self, downlink_key, Radio, RADIO};
use super::settings::{self, Settings};
use super::{Confirm, DeviceSpec, Happening, Out, Profile, Spec, Write};

/// The options a ChirpStack gateway takes.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "writes",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
    "application",
    "stale_minutes",
];

/// The ChirpStack profile.
#[derive(Clone, Debug)]
pub struct ChirpStack {
    /// The one application listened to, or all.
    application: Option<String>,
    /// Each device's application id and name, by DevEUI.
    devices: HashMap<String, (String, String)>,
    hinted: bool,
}

impl ChirpStack {
    /// The settings and profile of the gateway `id` on the broker at `addr`.
    pub fn from_options(
        id: &str,
        addr: &str,
        options: &Json,
    ) -> Result<(Settings, ChirpStack), String> {
        let (settings, o) = settings::read("chirpstack", id, addr, options, OPTIONS, "/lorawan")?;
        let application = match o.text("application")? {
            None => None,
            Some(id) => Some(settings::topic_part("application", Some(id), "")?),
        };
        Ok((
            settings,
            ChirpStack {
                application,
                devices: HashMap::new(),
                hinted: false,
            },
        ))
    }

    /// The device of an event, described when it is new or renamed.
    fn device(&mut self, app: &str, eui: &str, event: &Json, said: &mut Vec<Happening>) {
        let info = event.get("deviceInfo");
        let field = |key: &str| info.and_then(|i| text(i, key));
        let name = format!(
            "{}/{}",
            field("applicationName").unwrap_or(app),
            field("deviceName").unwrap_or(eui)
        );
        let known = self.devices.get(eui);
        if known.is_some_and(|(a, n)| a == app && *n == name) {
            return;
        }
        self.devices
            .insert(eui.to_string(), (app.to_string(), name.clone()));
        let mut points = lorawan::radio_points();
        points.extend(status_points());
        said.push(Happening::Device(DeviceSpec {
            key: eui.to_string(),
            name,
            points,
        }));
    }
}

fn status_points() -> Vec<Spec> {
    vec![
        Spec {
            unit: Some("%".into()),
            description: Some("Battery level, as the device last said it".into()),
            ..Spec::read(&format!("{RADIO}/battery"), "f64")
        },
        Spec {
            unit: Some("dB".into()),
            description: Some("Link margin, as the device last said it".into()),
            ..Spec::read(&format!("{RADIO}/margin"), "i64")
        },
    ]
}

impl Profile for ChirpStack {
    fn source(&self) -> &'static str {
        "ChirpStack"
    }

    fn connected(&mut self, _now: Instant) -> Vec<Happening> {
        let app = self.application.as_deref().unwrap_or("+");
        vec![Happening::Send(Out::Subscribe(vec![format!(
            "application/{app}/device/+/event/+"
        )]))]
    }

    fn message(&mut self, topic: &str, payload: &[u8], _now: Instant) -> Vec<Happening> {
        let parts: Vec<&str> = topic.split('/').collect();
        let ["application", app, "device", eui, "event", kind] = parts[..] else {
            return Vec::new();
        };
        if !matches!(kind, "up" | "status") {
            return Vec::new();
        }
        let event = match parse(payload) {
            Ok(event) => event,
            Err(_) if !self.hinted => {
                self.hinted = true;
                return vec![Happening::Hint(Some(
                    "ChirpStack sends its events as Protobuf: set json = true under \
                     [integration.mqtt] in chirpstack.toml"
                        .into(),
                ))];
            }
            Err(_) => return Vec::new(),
        };
        let mut said = Vec::new();
        if std::mem::take(&mut self.hinted) {
            said.push(Happening::Hint(None));
        }
        self.device(app, eui, &event, &mut said);
        let mut values = Vec::new();
        let int = |key: &str| event.get(key).and_then(Json::as_i64);
        if kind == "up" {
            if let Some(object) = event.get("object").filter(|o| !o.is_null()) {
                lorawan::fields(object, &mut values);
            }
            Radio {
                gateways: event
                    .get("rxInfo")
                    .and_then(Json::as_array)
                    .map_or(&[], Vec::as_slice),
                rssi: "rssi",
                snr: "snr",
                frame: int("fCnt"),
                port: int("fPort"),
                payload: text(&event, "data"),
                seen: text(&event, "time"),
            }
            .values(&mut values);
        } else {
            let unavailable = event.get("batteryLevelUnavailable").and_then(Json::as_bool)
                == Some(true)
                || event.get("externalPowerSource").and_then(Json::as_bool) == Some(true);
            if let Some(level) = event
                .get("batteryLevel")
                .and_then(Json::as_f64)
                .filter(|_| !unavailable)
            {
                values.push((format!("{RADIO}/battery"), Ok(Value::Float(level))));
            }
            values.push((
                format!("{RADIO}/margin"),
                Ok(Value::Int(int("margin").unwrap_or(0))),
            ));
        }
        said.push(Happening::Values(eui.to_string(), values));
        said
    }

    fn write(&mut self, device: &str, key: &str, value: &Value) -> Result<Write, String> {
        if key != downlink_key() {
            return Err("only lorawan/downlink takes writes".into());
        }
        let (app, _) = self
            .devices
            .get(device)
            .ok_or("no uplink from the device yet")?;
        let down = lorawan::downlink(value)?;
        let (field, body) = down.body();
        let mut message =
            json!({"devEui": device, "confirmed": down.confirmed, "fPort": down.port});
        message[field] = body;
        Ok(Write {
            out: vec![Out::json(
                format!("application/{app}/device/{device}/command/down"),
                &message,
            )],
            confirm: Confirm::Queued,
        })
    }
}

#[cfg(test)]
#[path = "chirpstack_tests.rs"]
mod tests;

//! The Things Stack (The Things Network v3): the devices of one
//! application.
//!
//! The broker is the cluster's MQTT server (such as
//! `mqtts://eu1.cloud.thethings.network`), the username the application's
//! (`<app-id>@ttn` on The Things Network, `<app-id>@<tenant>` on a Things
//! Industries cloud, the bare id on an open source deployment) and the
//! password an API key from its MQTT integration page.
//!
//! Each uplink (`v3/<user>/devices/<device>/up`) gives the device's decoded
//! payload, when it has a payload formatter: each field a point at
//! `<namespace>/<device>/<field>`. Beside them, under `lorawan/`, the
//! radio's view: rssi and snr at the best gateway, frame counter, port,
//! the bytes, and when. A write of `lorawan/downlink` is pushed to the
//! device's downlink queue.

use clasp_core::Value;
use serde_json::{json, Value as Json};
use std::collections::HashSet;
use std::time::Instant;

use super::json::{parse, text};
use super::lorawan::{self, downlink_key, Radio};
use super::settings::{self, Settings};
use super::{Confirm, DeviceSpec, Happening, Out, Profile, Write};

/// The options a The Things Stack gateway takes.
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

/// The Things Stack profile.
#[derive(Clone, Debug)]
pub struct ThingsStack {
    /// The application as its topics name it: `<app-id>@<tenant>`.
    application: String,
    devices: HashSet<String>,
}

impl ThingsStack {
    /// The settings and profile of the gateway `id` on the broker at `addr`.
    pub fn from_options(
        id: &str,
        addr: &str,
        options: &Json,
    ) -> Result<(Settings, ThingsStack), String> {
        let (settings, o) = settings::read("ttn", id, addr, options, OPTIONS, "/ttn")?;
        let application = o
            .text("application")?
            .or_else(|| settings.connection.username.clone())
            .ok_or(
                "The Things Stack needs the application's username (such as my-app@ttn) \
                 and an API key as the password",
            )?;
        let application = settings::topic_part("application", Some(application), "")?;
        Ok((
            settings,
            ThingsStack {
                application,
                devices: HashSet::new(),
            },
        ))
    }

    fn uplink(&mut self, device: &str, message: &Json) -> Vec<Happening> {
        let mut said = Vec::new();
        if self.devices.insert(device.to_string()) {
            said.push(Happening::Device(DeviceSpec {
                key: device.to_string(),
                name: device.to_string(),
                points: lorawan::radio_points(),
            }));
        }
        let Some(up) = message.get("uplink_message") else {
            return said;
        };
        let mut values = Vec::new();
        if let Some(decoded) = up.get("decoded_payload").filter(|d| !d.is_null()) {
            lorawan::fields(decoded, &mut values);
        }
        let int = |key: &str| up.get(key).and_then(Json::as_i64);
        Radio {
            gateways: up
                .get("rx_metadata")
                .and_then(Json::as_array)
                .map_or(&[], Vec::as_slice),
            rssi: "rssi",
            snr: "snr",
            frame: int("f_cnt"),
            port: int("f_port"),
            payload: text(up, "frm_payload"),
            seen: text(message, "received_at").or_else(|| text(up, "received_at")),
        }
        .values(&mut values);
        said.push(Happening::Values(device.to_string(), values));
        said
    }
}

impl Profile for ThingsStack {
    fn source(&self) -> &'static str {
        "The Things Stack"
    }

    fn at_most_once(&self) -> bool {
        true
    }

    fn connected(&mut self, _now: Instant) -> Vec<Happening> {
        vec![Happening::Send(Out::Subscribe(vec![format!(
            "v3/{}/devices/+/up",
            self.application
        )]))]
    }

    fn message(&mut self, topic: &str, payload: &[u8], _now: Instant) -> Vec<Happening> {
        let Some(rest) = topic
            .strip_prefix("v3/")
            .and_then(|t| t.strip_prefix(self.application.as_str()))
            .and_then(|t| t.strip_prefix("/devices/"))
        else {
            return Vec::new();
        };
        let Some(device) = rest.strip_suffix("/up") else {
            return Vec::new();
        };
        match parse(payload) {
            Ok(message) => self.uplink(device, &message),
            Err(_) => Vec::new(),
        }
    }

    fn write(&mut self, device: &str, key: &str, value: &Value) -> Result<Write, String> {
        if key != downlink_key() {
            return Err("only lorawan/downlink takes writes".into());
        }
        let down = lorawan::downlink(value)?;
        let (field, body) = down.body();
        let field = if field == "data" {
            "frm_payload"
        } else {
            "decoded_payload"
        };
        let mut one =
            json!({"f_port": down.port, "confirmed": down.confirmed, "priority": "NORMAL"});
        one[field] = body;
        Ok(Write {
            out: vec![Out::json(
                format!("v3/{}/devices/{device}/down/push", self.application),
                &json!({"downlinks": [one]}),
            )],
            confirm: Confirm::Queued,
        })
    }
}

#[cfg(test)]
#[path = "ttn_tests.rs"]
mod tests;

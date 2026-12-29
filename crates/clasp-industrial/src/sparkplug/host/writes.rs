//! Writes: a SET of a metric becomes an NCMD or DCMD, when writes are on,
//! the node is online, the metric is not read only and the value fits its
//! type. Anything else is refused and the metric's value put back. A write
//! the node does not answer with a new value within five seconds is put
//! back too. A metric's value goes back at most once a second, the last of
//! a burst at the next tick, so something that writes each value put back
//! again (another gateway, a broker echoing a topic) cannot spin.

use clasp_core::Value;
use srad_client::Client as _;
use srad_types::payload::{Metric, Payload};
use srad_types::topic::{DeviceMessage, DeviceTopic, NodeMessage, NodeTopic};
use std::time::{Duration, Instant};
use tracing::{info, warn};

use super::Gateway;
use crate::engine::status::{now_ms, LastWrite};
use crate::sparkplug::value::to_metric;

/// How long a node has to send the value written.
const ANSWER: Duration = Duration::from_secs(5);

/// The least time between two put backs of one metric.
const GAP: Duration = Duration::from_secs(1);

impl Gateway {
    pub(super) async fn write(&mut self, address: &str, value: Value) {
        let Some(known) = self.metrics.get(address) else {
            return;
        };
        let checked = if !self.settings.writes {
            Err("writes are off for this gateway".to_string())
        } else if known.read_only {
            Err("the node says the metric is read only".to_string())
        } else if !self.online.contains(&known.who) {
            Err("the node is offline".to_string())
        } else {
            to_metric(known.datatype, &value)
        };
        let metric_value = match checked {
            Ok(v) => v,
            Err(why) => return self.refuse(address, value, why),
        };
        let now = srad_types::utils::timestamp();
        let metric = Metric {
            name: known.alias.is_none().then(|| known.name.clone()),
            alias: known.alias,
            timestamp: Some(now),
            datatype: Some(known.datatype as u32),
            value: Some(metric_value.0),
            ..Default::default()
        };
        let payload = Payload {
            timestamp: Some(now),
            metrics: vec![metric],
            seq: None,
            uuid: None,
            body: None,
        };
        let who = known.who.clone();
        let unchanged = known.last.as_ref() == Some(&value);
        let sent = match &who.device {
            None => {
                let topic = NodeTopic::new(&who.group, NodeMessage::NCmd, &who.node);
                self.client.publish_node_message(topic, payload).await
            }
            Some(device) => {
                let topic = DeviceTopic::new(&who.group, DeviceMessage::DCmd, &who.node, device);
                self.client.publish_device_message(topic, payload).await
            }
        };
        if let Err(e) = sent {
            return self.refuse(address, value, format!("the broker did not take it: {e}"));
        }
        let point = self.relative(address).to_string();
        info!("{}: wrote {point} = {value:?}", self.status.target);
        self.status.wrote(&point, &value, None);
        if !unchanged {
            self.waiting
                .insert(address.to_string(), (Instant::now() + ANSWER, value));
        }
    }

    fn refuse(&mut self, address: &str, value: Value, why: String) {
        let point = self.relative(address).to_string();
        warn!("{}: write to {point} refused: {why}", self.status.target);
        self.status.wrote(&point, &value, Some(why));
        let last = self.metrics.get(address).and_then(|k| k.last.as_ref());
        if last != Some(&value) {
            self.put_back(address);
        }
    }

    /// Put the metric's last value back where a write landed, or owe it
    /// when one went back less than [`GAP`] ago.
    fn put_back(&mut self, address: &str) {
        let now = Instant::now();
        if let Some((at, owed)) = self.backs.get_mut(address) {
            if now.duration_since(*at) < GAP {
                *owed = true;
                return;
            }
        }
        if let Some(last) = self.metrics.get(address).and_then(|k| k.last.clone()) {
            self.pending.push((address.to_string(), last));
            self.backs.insert(address.to_string(), (now, false));
        }
    }

    /// Put back what is owed once its gap is over, and forget the rest.
    fn put_back_owed(&mut self, now: Instant) {
        let due: Vec<String> = self
            .backs
            .iter()
            .filter(|(_, (at, owed))| *owed && now.duration_since(*at) >= GAP)
            .map(|(address, _)| address.clone())
            .collect();
        self.backs
            .retain(|_, (at, owed)| *owed || now.duration_since(*at) < GAP);
        for address in due {
            self.backs.remove(&address);
            self.put_back(&address);
        }
    }

    /// Writes no node has answered in time: their metrics' values go back.
    pub(super) fn expire(&mut self, now: Instant) {
        self.put_back_owed(now);
        let late: Vec<(String, Value)> = self
            .waiting
            .iter()
            .filter(|(_, (by, _))| *by <= now)
            .map(|(a, (_, v))| (a.clone(), v.clone()))
            .collect();
        for (address, value) in late {
            self.waiting.remove(&address);
            let point = self.relative(&address).to_string();
            warn!(
                "{}: the node sent no new value for {point} after a write",
                self.status.target
            );
            self.put_back(&address);
            self.status.last_write = Some(LastWrite {
                point,
                value,
                ok: false,
                why: Some("the node sent no new value within 5 seconds".into()),
                at: now_ms(),
            });
        }
    }
}

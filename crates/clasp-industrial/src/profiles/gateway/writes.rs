//! Writes: a SET of a point goes to the broker as the profile says, when
//! writes are on, the point takes writes, and the broker, the software and
//! the device are there. Anything else is refused and the point's value
//! put back. A write the device does not answer within ten seconds, or the
//! software answers with a refusal, is put back too. A point's value goes
//! back at most once a second, the last of a burst at the next tick, so
//! something that writes each value put back again cannot spin.

use clasp_core::Value;
use std::time::{Duration, Instant};
use tracing::{info, warn};

use super::Gateway;
use crate::engine::status::{now_ms, LastWrite};
use crate::profiles::Confirm;

/// How long a device or the software has to answer a write.
const ANSWER: Duration = Duration::from_secs(10);

/// The least time between two put backs of one point.
const GAP: Duration = Duration::from_secs(1);

impl Gateway {
    pub(super) async fn write(&mut self, address: &str, value: Value) {
        let Some(known) = self.points.get(address) else {
            return;
        };
        let source = self.profile.source();
        let offline = self
            .devices
            .get(&known.device)
            .is_some_and(|u| u.online == Some(false));
        let checked = if !self.settings.writes {
            Err("writes are off for this gateway".to_string())
        } else if known.spec.event || !known.spec.writable {
            Err(format!("{source} says the point is read only"))
        } else if !self.up {
            Err("the broker is not connected".to_string())
        } else if self.source == Some(false) {
            Err(format!("{source} is offline"))
        } else if offline {
            Err("the device is offline".to_string())
        } else {
            let (device, key) = (known.device.clone(), known.spec.key.clone());
            self.profile.write(&device, &key, &value)
        };
        let write = match checked {
            Ok(write) => write,
            Err(why) => return self.refuse(address, value, why),
        };
        for out in write.out {
            if !self.send(out) {
                return self.refuse(address, value, "the broker did not take it".into());
            }
        }
        let point = self.relative(address).to_string();
        info!("{}: wrote {point} = {value:?}", self.status.target);
        self.status.wrote(&point, &value, None);
        let Some(known) = self.points.get(address) else {
            return;
        };
        let unchanged = known.last.as_ref() == Some(&value);
        let deadline = Instant::now() + ANSWER;
        match write.confirm {
            Confirm::Value if known.spec.readable && !unchanged => {
                self.waiting.insert(address.to_string(), (deadline, value));
            }
            Confirm::Answer(token) => {
                self.answers
                    .insert(token, (address.to_string(), value, deadline));
            }
            _ => {}
        }
    }

    /// The software's answer to a write.
    pub(super) fn answered(&mut self, token: u64, outcome: Result<(), String>) {
        let Some((address, value, _)) = self.answers.remove(&token) else {
            return;
        };
        if let Err(why) = outcome {
            self.failed(&address, value, why);
        }
    }

    fn refuse(&mut self, address: &str, value: Value, why: String) {
        let point = self.relative(address).to_string();
        warn!("{}: write to {point} refused: {why}", self.status.target);
        self.status.wrote(&point, &value, Some(why));
        let last = self.points.get(address).and_then(|k| k.last.as_ref());
        if last != Some(&value) {
            self.put_back(address);
        }
    }

    /// A write that went out and did not land: counted as refused, so the
    /// status says so at once.
    fn failed(&mut self, address: &str, value: Value, why: String) {
        let point = self.relative(address).to_string();
        warn!("{}: write to {point} failed: {why}", self.status.target);
        self.put_back(address);
        self.status.refused += 1;
        self.status.last_write = Some(LastWrite {
            point,
            value,
            ok: false,
            why: Some(why),
            at: now_ms(),
        });
    }

    /// Put the point's last value back where a write landed, or owe it
    /// when one went back less than [`GAP`] ago.
    fn put_back(&mut self, address: &str) {
        let now = Instant::now();
        if let Some((at, owed)) = self.backs.get_mut(address) {
            if now.duration_since(*at) < GAP {
                *owed = true;
                return;
            }
        }
        if let Some(last) = self.points.get(address).and_then(|k| k.last.clone()) {
            self.set(address.to_string(), last);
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

    /// Writes not answered in time: their points' values go back.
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
            let why = "the device sent no new value within 10 seconds".to_string();
            self.failed(&address, value, why);
        }
        let unanswered: Vec<u64> = self
            .answers
            .iter()
            .filter(|(_, (_, _, by))| *by <= now)
            .map(|(token, _)| *token)
            .collect();
        for token in unanswered {
            if let Some((address, value, _)) = self.answers.remove(&token) {
                let why = format!("{} did not answer within 10 seconds", self.profile.source());
                self.failed(&address, value, why);
            }
        }
    }
}

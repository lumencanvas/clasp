//! Putting the device's value back over a refused write, at most once a
//! [`GAP`] for each point.
//!
//! A refused write leaves the router holding a value the device does not
//! have, so the device's value is published again. Something that writes
//! again at once would get a value back for every write, as fast as the
//! router delivers: a slider dragged on a read only point, an MQTT broker
//! that sends a topic back to the bridge that published it, or another
//! gateway with a point at the same address, which takes each value put
//! back as a write and refuses it in turn. So after one, the point's
//! refusals wait out the gap; the device's value goes back then, once, and
//! the log says how many were refused meanwhile.

use clasp_bridge::BridgeEvent;
use clasp_core::Value;
use std::time::{Duration, Instant};
use tracing::warn;

use super::Engine;

pub(super) const GAP: Duration = Duration::from_secs(1);

/// One point's put backs.
#[derive(Clone, Default)]
pub(super) struct PutBack {
    /// When a value last went back.
    at: Option<Instant>,
    /// Refusals since then, waiting for the gap to pass.
    owed: u32,
    /// The last of them: its value and why it was refused.
    last: Option<(Value, String)>,
}

impl Engine {
    /// Report the refused write `value` to point `index` and put the
    /// device's value back, or leave both for the end of the gap when one
    /// went back less than [`GAP`] ago.
    pub(super) async fn refused(&mut self, index: usize, value: Value, why: String) {
        let point = &self.device.points[index];
        self.status.wrote(&point.name, &value, Some(why.clone()));
        let now = Instant::now();
        let slot = &mut self.put_back[index];
        if slot.at.is_some_and(|at| now.duration_since(at) < GAP) {
            slot.owed += 1;
            slot.last = Some((value, why));
            return;
        }
        slot.at = Some(now);
        warn!(
            "{}: write to {} refused: {why}",
            self.status.target, point.name
        );
        let text = format!("write to {} refused: {why}", point.name);
        self.put_back(index, &value);
        // The value goes back before the error is reported.
        self.flush().await;
        self.event(BridgeEvent::Error(text)).await;
    }

    /// When the first point waiting out its gap is due.
    pub(super) fn next_put_back(&self) -> Option<Instant> {
        self.put_back
            .iter()
            .filter(|slot| slot.owed > 0)
            .filter_map(|slot| slot.at)
            .min()
            .map(|at| at + GAP)
    }

    /// Put back the device's value at each point whose gap is over.
    pub(super) async fn put_back_owed(&mut self) {
        let now = Instant::now();
        for index in 0..self.put_back.len() {
            let slot = &mut self.put_back[index];
            let due = slot.owed > 0 && slot.at.is_some_and(|at| now.duration_since(at) >= GAP);
            if !due {
                continue;
            }
            let owed = std::mem::take(&mut slot.owed);
            let Some((value, why)) = slot.last.take() else {
                continue;
            };
            slot.at = Some(now);
            let point = &self.device.points[index];
            let text = format!(
                "write to {} refused {owed} more {} within a second ({why}): a client \
                 writing that often, or another bridge setting {}?",
                point.name,
                if owed == 1 { "time" } else { "times" },
                point.address
            );
            warn!("{}: {text}", self.status.target);
            self.put_back(index, &value);
            self.flush().await;
            self.event(BridgeEvent::Error(text)).await;
        }
    }

    /// Publish point `index`'s value where the refused `value` landed,
    /// unless they are the same.
    fn put_back(&mut self, index: usize, value: &Value) {
        if self.values[index].as_ref() == Some(value) {
            return;
        }
        let back = self.values[index].clone().unwrap_or(Value::Null);
        self.publish(self.device.points[index].address.clone(), back);
    }
}

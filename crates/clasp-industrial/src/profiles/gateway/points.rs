//! The devices and their points: placed at addresses, given their values,
//! and marked when they are not good.

use clasp_core::{Message, PublishMessage, SetMessage, SignalType, Value};
use std::collections::HashSet;
use std::time::Instant;

use super::{Gateway, Known, Unit};
use crate::mqtt::names;
use crate::profiles::{DeviceSpec, Happening, Spec};

/// What a point that is not good says.
const OFFLINE: &str = "offline";
const REMOVED: &str = "removed";

impl Gateway {
    pub(super) fn happen(&mut self, happening: Happening) {
        match happening {
            Happening::Source(running) => {
                if self.source != Some(running) {
                    self.source = Some(running);
                    self.refresh_all();
                }
            }
            Happening::Devices(list) => {
                let listed: HashSet<String> = list.iter().map(|d| d.key.clone()).collect();
                let gone: Vec<String> = self
                    .devices
                    .keys()
                    .filter(|k| !listed.contains(*k))
                    .cloned()
                    .collect();
                for key in gone {
                    self.remove_device(&key);
                }
                for device in list {
                    self.describe(device);
                }
            }
            Happening::Device(device) => self.describe(device),
            Happening::Online(key, online) => {
                if let Some(unit) = self.devices.get_mut(&key) {
                    if unit.online != Some(online) {
                        unit.online = Some(online);
                        self.refresh(&key);
                    }
                }
            }
            Happening::Values(key, values) => self.values(&key, values),
            Happening::Event(key, point, value) => self.momentary(&key, &point, value),
            Happening::Hint(hint) => self.hint = hint,
            Happening::Answer(..) | Happening::Send(_) => {}
        }
    }

    /// A device, new or described again. Its described points are replaced;
    /// those learned from values stay. A new name moves every point.
    fn describe(&mut self, device: DeviceSpec) {
        let folder = folder(&device.name);
        let moved = self
            .devices
            .get(&device.key)
            .is_some_and(|u| u.folder != folder);
        let mut carried: Vec<(Spec, bool, Option<Value>)> = Vec::new();
        if moved {
            for (spec, learned, last) in self.remove_points(&device.key, |_| true) {
                carried.push((spec, learned, last));
            }
        }
        let unit = self.devices.entry(device.key.clone()).or_insert(Unit {
            folder: folder.clone(),
            online: None,
            seen: None,
            stale: false,
        });
        unit.folder = folder;
        let described: HashSet<&str> = device.points.iter().map(|s| s.key.as_str()).collect();
        // Points described before and no longer, unless learned.
        let dropped = self.remove_points(&device.key, |k| {
            !k.learned && !described.contains(k.spec.key.as_str())
        });
        let mut changed = moved || !dropped.is_empty();
        for spec in device.points {
            let last = carried
                .iter()
                .position(|(s, _, _)| s.key == spec.key)
                .and_then(|i| carried.swap_remove(i).2);
            changed |= self.place_point(&device.key, spec, false, last);
        }
        // Learned points that moved with the device.
        for (spec, learned, last) in carried {
            if learned {
                self.place_point(&device.key, spec, true, last);
            }
        }
        if changed {
            self.announce = true;
        }
        self.refresh(&device.key);
    }

    /// Put `spec` of `device` at its address, or update the point already
    /// there. True when what is announced changed.
    fn place_point(
        &mut self,
        device: &str,
        spec: Spec,
        learned: bool,
        last: Option<Value>,
    ) -> bool {
        let key = (device.to_string(), spec.key.clone());
        if let Some(address) = self.by_key.get(&key).cloned() {
            let known = self.points.get_mut(&address).expect("indexed point");
            let changed = known.spec != spec || known.learned != learned;
            known.spec = spec;
            known.learned = learned;
            return changed;
        }
        let address = self.place(device, &spec.path);
        let publish = last.clone();
        self.points.insert(
            address.clone(),
            Known {
                device: device.to_string(),
                spec,
                learned,
                last: None,
                bad: None,
                quality: None,
            },
        );
        self.by_key.insert(key, address.clone());
        if let Some(value) = publish {
            self.set_value(&address, value);
        }
        true
    }

    /// A unique address for `device`'s point at `path`.
    fn place(&self, device: &str, path: &str) -> String {
        let folder = self
            .devices
            .get(device)
            .map_or_else(|| folder(device), |u| u.folder.clone());
        let base = format!("{}/{folder}/{}", self.settings.namespace, names::path(path));
        let mut address = base.clone();
        let mut n = 2;
        while self.points.contains_key(&address) {
            address = format!("{base}_{n}");
            n += 1;
        }
        address
    }

    /// Take away `device`'s points that `which` picks, marking them
    /// removed; what they were, for a device that moved.
    fn remove_points(
        &mut self,
        device: &str,
        which: impl Fn(&Known) -> bool,
    ) -> Vec<(Spec, bool, Option<Value>)> {
        let addresses: Vec<String> = self
            .points
            .iter()
            .filter(|(_, k)| k.device == device && which(k))
            .map(|(a, _)| a.clone())
            .collect();
        let mut out = Vec::new();
        for address in addresses {
            self.set_quality(&address, Some(REMOVED.into()));
            if let Some(known) = self.points.remove(&address) {
                self.by_key
                    .remove(&(device.to_string(), known.spec.key.clone()));
                self.waiting.remove(&address);
                out.push((known.spec, known.learned, known.last));
            }
        }
        out
    }

    fn remove_device(&mut self, device: &str) {
        if !self.remove_points(device, |_| true).is_empty() {
            self.announce = true;
        }
        self.devices.remove(device);
    }

    fn values(&mut self, device: &str, values: Vec<(String, Result<Value, String>)>) {
        if !self.devices.contains_key(device) {
            self.devices.insert(
                device.to_string(),
                Unit {
                    folder: folder(device),
                    online: None,
                    seen: None,
                    stale: false,
                },
            );
        }
        let unit = self.devices.get_mut(device).expect("just added");
        unit.seen = Some(Instant::now());
        let was_stale = std::mem::take(&mut unit.stale);
        for (key, got) in values {
            let index = (device.to_string(), key.clone());
            let address = match self.by_key.get(&index).cloned() {
                Some(address) => address,
                None => {
                    let Ok(value) = &got else { continue };
                    if value == &Value::Null {
                        continue;
                    }
                    self.place_point(device, Spec::learned(&key, value), true, None);
                    self.announce = true;
                    self.by_key[&index].clone()
                }
            };
            self.waiting.remove(&address);
            let Some(known) = self.points.get_mut(&address) else {
                continue;
            };
            if known.spec.event {
                if let Ok(value) = got {
                    self.publish_event(&address, value);
                }
                continue;
            }
            match got {
                Ok(Value::Null) => {}
                Ok(value) => {
                    known.bad = None;
                    self.set_value(&address, value);
                }
                Err(why) => known.bad = Some(why),
            }
            self.refresh_point(&address);
        }
        if was_stale {
            self.refresh(device);
        }
    }

    fn momentary(&mut self, device: &str, key: &str, value: Value) {
        let index = (device.to_string(), key.to_string());
        let Some(address) = self.by_key.get(&index).cloned() else {
            let mut spec = Spec::learned(key, &value);
            spec.event = true;
            self.place_point(device, spec, true, None);
            self.announce = true;
            let address = self.by_key[&index].clone();
            return self.publish_event(&address, value);
        };
        self.publish_event(&address, value);
    }

    fn publish_event(&mut self, address: &str, value: Value) {
        self.pending.push(Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Event),
            value: Some(value),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        }));
    }

    /// Publish `value` at `address` when it is new.
    pub(super) fn set_value(&mut self, address: &str, value: Value) {
        let Some(known) = self.points.get_mut(address) else {
            return;
        };
        if known.last.as_ref() == Some(&value) {
            return;
        }
        known.last = Some(value.clone());
        self.set(address.to_string(), value);
    }

    pub(super) fn set(&mut self, address: String, value: Value) {
        self.pending.push(Message::Set(SetMessage {
            address,
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }));
    }

    /// Every point's quality again, as the broker or the software changed.
    pub(super) fn refresh_all(&mut self) {
        let addresses: Vec<String> = self.points.keys().cloned().collect();
        for address in addresses {
            self.refresh_point(&address);
        }
    }

    fn refresh(&mut self, device: &str) {
        let addresses: Vec<String> = self
            .points
            .iter()
            .filter(|(_, k)| k.device == device)
            .map(|(a, _)| a.clone())
            .collect();
        for address in addresses {
            self.refresh_point(&address);
        }
    }

    /// The quality a point should show, published when it changed.
    fn refresh_point(&mut self, address: &str) {
        let Some(known) = self.points.get(address) else {
            return;
        };
        if known.spec.event || !known.spec.readable {
            return;
        }
        let unit = self.devices.get(&known.device);
        let offline =
            !self.up || self.source == Some(false) || unit.is_some_and(|u| u.online == Some(false));
        let quality = if offline {
            Some(OFFLINE.to_string())
        } else if let Some(bad) = &known.bad {
            Some(bad.clone())
        } else if unit.is_some_and(|u| u.stale) {
            let minutes = self
                .settings
                .stale_after
                .map_or(0, |d| d.as_secs().div_ceil(60));
            Some(format!("uncertain: nothing heard for {minutes} minutes"))
        } else {
            None
        };
        self.set_quality(address, quality);
    }

    fn set_quality(&mut self, address: &str, quality: Option<String>) {
        let Some(known) = self.points.get_mut(address) else {
            return;
        };
        if known.quality == quality {
            return;
        }
        known.quality = quality.clone();
        let at = format!(
            "{}/_quality/{}",
            self.settings.namespace,
            self.relative(address)
        );
        self.set(at, quality.map_or(Value::Null, Value::String));
    }

    /// Devices silent for longer than `stale_after`.
    pub(super) fn stale(&mut self, now: Instant) {
        let Some(after) = self.settings.stale_after else {
            return;
        };
        let silent: Vec<String> = self
            .devices
            .iter()
            .filter(|(_, u)| !u.stale && u.seen.is_some_and(|s| now.duration_since(s) >= after))
            .map(|(k, _)| k.clone())
            .collect();
        for key in silent {
            if let Some(unit) = self.devices.get_mut(&key) {
                unit.stale = true;
            }
            self.refresh(&key);
        }
    }

    pub(super) fn relative<'a>(&self, address: &'a str) -> &'a str {
        address
            .strip_prefix(self.settings.namespace.as_str())
            .map_or(address, |a| a.trim_start_matches('/'))
    }
}

/// A device's name as its address folder: `/` folders as segments, and
/// never one that starts like the gateway's own `_status`.
fn folder(name: &str) -> String {
    let path = names::path(name);
    if path.starts_with('_') {
        format!("d{path}")
    } else {
        path
    }
}

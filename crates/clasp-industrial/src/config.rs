//! A device's config: its namespace, poll groups, write switch and points,
//! from the bridge's JSON options, checked against its driver.

use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use crate::datatype::{Kind, Order};
use crate::driver::Driver;
use crate::point::{Access, DeadbandConfig, Point, PointConfig, Scale};

/// The options every industrial bridge takes; a driver adds its own.
pub const COMMON_OPTIONS: &[&str] = &[
    "namespace",
    "interval_ms",
    "groups",
    "writes",
    "max_gap",
    "max_block",
    "points",
    "points_csv",
];

/// The fastest poll allowed, so a typo cannot flood a device.
pub const MIN_INTERVAL: Duration = Duration::from_millis(10);
const MAX_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// A poll group: points read together, this often.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub interval: Duration,
}

/// A device, ready to poll.
#[derive(Clone, Debug)]
pub struct Device {
    pub namespace: String,
    /// The first is `default`, at `interval_ms`.
    pub groups: Vec<Group>,
    pub points: Vec<Point>,
    /// Whether writes reach the device at all. Off unless the config turns
    /// it on.
    pub writes: bool,
    /// Unread units allowed inside one block read, to merge reads of
    /// nearby points. 0 reads only adjacent points together.
    pub max_gap: u32,
    /// The most units one read takes, below the protocol's own limit.
    pub max_block: Option<u32>,
}

#[derive(Deserialize)]
struct Common {
    namespace: Option<String>,
    interval_ms: Option<u64>,
    #[serde(default)]
    groups: BTreeMap<String, u64>,
    #[serde(default)]
    writes: bool,
    #[serde(default)]
    max_gap: u32,
    max_block: Option<u32>,
    #[serde(default)]
    points: Vec<PointConfig>,
    points_csv: Option<String>,
}

impl Device {
    /// The device `options` describe, for `driver`. `driver_options` are
    /// the option names the driver reads; any other name is refused, so a
    /// misspelt `writes` does not pass unnoticed.
    pub fn build(
        options: &serde_json::Value,
        driver: &dyn Driver,
        driver_options: &[&str],
        default_namespace: &str,
    ) -> Result<Device, String> {
        let empty = serde_json::Map::new();
        let map = match options {
            serde_json::Value::Object(map) => map,
            serde_json::Value::Null => &empty,
            _ => return Err("options must be an object".into()),
        };
        if let Some(unknown) = map.keys().find(|k| {
            !COMMON_OPTIONS.contains(&k.as_str()) && !driver_options.contains(&k.as_str())
        }) {
            return Err(format!("{unknown:?} is not an option of this bridge"));
        }
        let common_only: serde_json::Map<_, _> = map
            .iter()
            .filter(|(k, _)| COMMON_OPTIONS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let common: Common = serde_json::from_value(serde_json::Value::Object(common_only))
            .map_err(|e| format!("options: {e}"))?;

        let namespace = namespace(common.namespace.as_deref(), default_namespace)?;
        let groups = groups(common.interval_ms, &common.groups)?;
        let mut configs = common.points;
        if let Some(csv) = &common.points_csv {
            configs.extend(crate::csv::points_from_csv(csv)?);
        }
        if configs.is_empty() {
            return Err("a device needs at least one point".into());
        }
        if common.max_block == Some(0) {
            return Err("max_block must be at least 1".into());
        }

        let mut names = HashSet::new();
        let mut addresses = HashSet::new();
        let mut points = Vec::with_capacity(configs.len());
        for config in &configs {
            let point = point(config, driver, &namespace, &groups)
                .map_err(|e| format!("point {:?}: {e}", config.name))?;
            if !names.insert(point.name.clone()) {
                return Err(format!("two points are named {:?}", point.name));
            }
            if !addresses.insert(point.address.clone()) {
                return Err(format!("two points are at {}", point.address));
            }
            points.push(point);
        }
        Ok(Device {
            namespace,
            groups,
            points,
            writes: common.writes,
            max_gap: common.max_gap,
            max_block: common.max_block,
        })
    }

    /// Where the device's status is published.
    pub fn status_address(&self) -> String {
        format!("{}/_status", self.namespace)
    }

    /// Where a bad point's reason is published.
    pub fn quality_address(&self, point: &Point) -> String {
        format!("{}/_quality/{}", self.namespace, point.name)
    }

    /// Where a point with `arm` is armed.
    pub fn arm_address(&self, point: &Point) -> String {
        format!("{}/_arm/{}", self.namespace, point.name)
    }
}

fn point(
    config: &PointConfig,
    driver: &dyn Driver,
    namespace: &str,
    groups: &[Group],
) -> Result<Point, String> {
    if !is_segment(&config.name) {
        return Err("a name is letters, digits, '_', '-' and '.'".into());
    }
    let relative = config.address.as_deref().unwrap_or(&config.name);
    let relative = relative.trim_matches('/');
    if relative.starts_with('_') {
        return Err("addresses starting with '_' are the gateway's own".into());
    }
    if relative.is_empty() || !relative.split('/').all(is_segment) {
        return Err(format!(
            "address {relative:?} must be segments of letters, digits, '_', '-' and '.'"
        ));
    }
    let given = config
        .kind
        .as_deref()
        .map(|name| Kind::parse(name, config.length))
        .transpose()?;
    let probe = given.unwrap_or(Kind::Bool);
    let location = driver.locate(&config.source, probe)?;
    let kind = match given {
        Some(kind) => kind,
        None => {
            let kind = driver.default_kind(&location);
            driver.locate(&config.source, kind)?;
            kind
        }
    };
    let area = driver.area(location.area);
    let access = config
        .access
        .as_deref()
        .map(Access::parse)
        .transpose()?
        .unwrap_or(Access::Read);
    if access.writable() && !area.writable {
        return Err(format!("{} cannot be written", area.name));
    }
    if area.units(kind, location.bit) > area.max_units {
        return Err(format!(
            "a {} this long is more than one read of {} takes",
            kind.name(),
            area.name
        ));
    }
    let order = config
        .order
        .as_deref()
        .map(Order::parse)
        .transpose()?
        .unwrap_or_default();
    let scale = match &config.scale {
        Some(_) if !kind.is_numeric() => return Err(format!("a {} has no scale", kind.name())),
        Some(scale) => Some(Scale::from_config(scale)?),
        None => None,
    };
    let range = match config.range {
        Some([low, high]) if low < high && low.is_finite() && high.is_finite() => Some((low, high)),
        Some(_) => return Err("range is [lowest, highest]".into()),
        None => None,
    };
    let deadband = match &config.deadband {
        None => 0.0,
        Some(_) if !kind.is_numeric() => return Err(format!("a {} has no deadband", kind.name())),
        Some(DeadbandConfig::Absolute(n)) if *n >= 0.0 && n.is_finite() => *n,
        Some(DeadbandConfig::Absolute(_)) => return Err("a deadband is not negative".into()),
        Some(DeadbandConfig::Text(text)) => {
            let percent = text
                .trim()
                .strip_suffix('%')
                .and_then(|n| n.trim().parse::<f64>().ok())
                .filter(|n| (0.0..=100.0).contains(n))
                .ok_or_else(|| format!("deadband {text:?} is a number or a percent like \"2%\""))?;
            let (low, high) = range.ok_or("a deadband in percent needs the point's range")?;
            (high - low) * percent / 100.0
        }
    };
    let group = match config.group.as_deref() {
        None => 0,
        Some(name) => groups
            .iter()
            .position(|g| g.name == name)
            .ok_or_else(|| format!("there is no poll group {name:?}"))?,
    };
    let arm = match config.arm {
        None => None,
        Some(_) if !access.writable() => return Err("only a point that is written is armed".into()),
        Some(seconds) if seconds > 0.0 && seconds <= 3600.0 => {
            Some(Duration::from_secs_f64(seconds))
        }
        Some(_) => return Err("arm is a number of seconds, up to 3600".into()),
    };
    Ok(Point {
        name: config.name.clone(),
        address: format!("{namespace}/{relative}"),
        source: config.source.clone(),
        location,
        kind,
        order,
        scale,
        deadband,
        unit: config.unit.clone().filter(|u| !u.is_empty()),
        range,
        access,
        group,
        arm,
        description: config.description.clone().filter(|d| !d.is_empty()),
    })
}

fn groups(interval_ms: Option<u64>, named: &BTreeMap<String, u64>) -> Result<Vec<Group>, String> {
    let interval = |name: &str, ms: u64| {
        let interval = Duration::from_millis(ms);
        if !(MIN_INTERVAL..=MAX_INTERVAL).contains(&interval) {
            return Err(format!(
                "poll group {name:?}: an interval is from 10 ms to 24 hours"
            ));
        }
        Ok(interval)
    };
    let mut groups = vec![Group {
        name: "default".into(),
        interval: interval("default", interval_ms.unwrap_or(1000))?,
    }];
    for (name, ms) in named {
        if name == "default" {
            groups[0].interval = interval(name, *ms)?;
            continue;
        }
        if !is_segment(name) {
            return Err(format!(
                "poll group {name:?}: a name is letters, digits, '_', '-' and '.'"
            ));
        }
        groups.push(Group {
            name: name.clone(),
            interval: interval(name, *ms)?,
        });
    }
    Ok(groups)
}

/// The namespace option, or `default`: one or more plain segments.
pub fn namespace(given: Option<&str>, default: &str) -> Result<String, String> {
    let Some(raw) = given.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default.to_string());
    };
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty() || !trimmed.split('/').all(is_segment) {
        return Err(format!(
            "namespace {raw:?} must be one or more segments, such as /plant/press1"
        ));
    }
    Ok(format!("/{trimmed}"))
}

fn is_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;

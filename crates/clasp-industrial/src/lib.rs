//! Industrial protocol gateways for CLASP.
//!
//! A device (a PLC, a meter, a drive) becomes a set of params under one
//! namespace: each point a value, polled and published when it changes,
//! with its type, unit and range announced. Points marked writable take
//! writes, once the device's writes are turned on.
//!
//! Alongside the points the gateway keeps:
//!
//! - `<namespace>/_status`: `state` (`connecting`, `up`, `down`,
//!   `stopped`), `since`, `error`, poll and write counters, the last write;
//! - `<namespace>/_quality/<point>`: why a point is bad (the device refused
//!   its read, or its bytes are not a value), cleared when it is good;
//! - `<namespace>/_arm/<point>`: set true to arm a point that asks for it.
//!
//! The device is the source of truth. Values a router held from before a
//! restart are compared with the device, never written to it.
//!
//! Hosts (the bridge service, `clasp bridge`, a relay hosting bridges) ask
//! [`handles`] and [`create_bridge`] before `clasp_bridge::create_bridge`.

#[cfg(feature = "ads")]
pub mod ads;
pub mod announce;
#[cfg(feature = "bacnet")]
pub mod bacnet;
pub mod bridge;
pub mod browse;
#[cfg(feature = "can")]
pub mod can;
pub mod config;
pub mod csv;
pub mod datatype;
pub mod driver;
mod engine;
pub mod ets;
#[cfg(test)]
mod fake;
#[cfg(feature = "fins")]
pub mod fins;
#[cfg(feature = "iec104")]
pub mod iec104;
#[cfg(feature = "iec61850")]
pub mod iec61850;
#[cfg(feature = "knx")]
pub mod knx;
#[cfg(feature = "logix")]
pub mod logix;
#[cfg(feature = "mbus")]
pub mod mbus;
#[cfg(feature = "melsec")]
pub mod melsec;
pub mod memory;
#[cfg(feature = "modbus")]
pub mod modbus;
#[cfg(any(
    feature = "sparkplug",
    feature = "mqtt-profiles",
    feature = "opcua-pubsub"
))]
pub mod mqtt;
#[cfg(feature = "mtconnect")]
pub mod mtconnect;
#[cfg(feature = "opcua")]
pub mod opcua;
pub mod point;
#[cfg(feature = "mqtt-profiles")]
pub mod profiles;
#[cfg(feature = "opcua-pubsub")]
pub mod pubsub;
#[cfg(feature = "s7")]
pub mod s7;
#[cfg(any(feature = "sparkplug", feature = "opcua-server"))]
mod shape;
#[cfg(feature = "sparkplug")]
pub mod sparkplug;
pub mod studio;
pub mod tia;

pub use bridge::IndustrialBridge;
pub use browse::{browse, browses, points_csv, Browsed, Found};
pub use config::Device;
pub use csv::points_from_csv;
pub use datatype::{Kind, Order};
pub use driver::{Driver, DriverError, Reading, Sources};
pub use memory::{AreaInfo, Location, Memory, MemoryDriver, Planning, Unit, Written};
pub use point::{Access, Point, PointConfig};

use clasp_bridge::{Bridge, BridgeError, BridgeSpec};

/// Every protocol this crate knows, built in or not.
const ALL: &[&str] = &[
    "modbus",
    "modbus-rtu",
    "opcua",
    "opcua-server",
    "s7",
    "melsec",
    "fins",
    "logix",
    "ads",
    "bacnet",
    "knx",
    "iec104",
    "iec61850",
    "iec61850-goose",
    "can",
    "j1939",
    "canopen",
    "mbus",
    "sparkplug",
    "sparkplug-edge",
    "zigbee2mqtt",
    "zwave-js-ui",
    "chirpstack",
    "ttn",
    "mtconnect",
    "opcua-pubsub",
];

/// Whether `protocol` is one of this crate's, so a host sends it here.
pub fn handles(protocol: &str) -> bool {
    ALL.contains(&protocol)
}

/// The protocols this build can create.
pub fn protocols() -> Vec<&'static str> {
    [
        ("modbus", cfg!(feature = "modbus")),
        ("modbus-rtu", cfg!(feature = "modbus-rtu")),
        ("opcua", cfg!(feature = "opcua")),
        ("opcua-server", cfg!(feature = "opcua-server")),
        ("s7", cfg!(feature = "s7")),
        ("melsec", cfg!(feature = "melsec")),
        ("fins", cfg!(feature = "fins")),
        ("mtconnect", cfg!(feature = "mtconnect")),
        ("knx", cfg!(feature = "knx")),
        ("iec104", cfg!(feature = "iec104")),
        ("iec61850", cfg!(feature = "iec61850")),
        ("iec61850-goose", cfg!(feature = "iec61850-goose")),
        ("can", cfg!(feature = "can")),
        ("j1939", cfg!(feature = "can")),
        ("canopen", cfg!(feature = "can")),
        ("mbus", cfg!(feature = "mbus")),
        ("logix", cfg!(feature = "logix")),
        ("ads", cfg!(feature = "ads")),
        ("bacnet", cfg!(feature = "bacnet")),
        ("sparkplug", cfg!(feature = "sparkplug")),
        ("sparkplug-edge", cfg!(feature = "sparkplug")),
        ("zigbee2mqtt", cfg!(feature = "mqtt-profiles")),
        ("zwave-js-ui", cfg!(feature = "mqtt-profiles")),
        ("chirpstack", cfg!(feature = "mqtt-profiles")),
        ("ttn", cfg!(feature = "mqtt-profiles")),
        ("opcua-pubsub", cfg!(feature = "opcua-pubsub")),
    ]
    .into_iter()
    .filter(|(_, on)| *on)
    .map(|(name, _)| name)
    .collect()
}

/// The option names `protocol` takes: the common ones and its driver's.
pub fn options(protocol: &str) -> Vec<&'static str> {
    // Sparkplug has no points or polling: its own options only.
    #[cfg(feature = "sparkplug")]
    if protocol == "sparkplug" {
        return sparkplug::OPTIONS.to_vec();
    }
    #[cfg(feature = "sparkplug")]
    if protocol == "sparkplug-edge" {
        return sparkplug::EDGE_OPTIONS.to_vec();
    }
    #[cfg(feature = "opcua-server")]
    if protocol == "opcua-server" {
        return opcua::server::OPTIONS.to_vec();
    }
    // An agent describes its machines: no points or poll groups.
    #[cfg(feature = "mtconnect")]
    if protocol == "mtconnect" {
        return mtconnect::OPTIONS.to_vec();
    }
    // Publishers describe their data sets: no points or polling.
    #[cfg(feature = "opcua-pubsub")]
    if protocol == "opcua-pubsub" {
        return pubsub::OPTIONS.to_vec();
    }
    // A profile's devices come from the software: no points or polling.
    #[cfg(feature = "mqtt-profiles")]
    if profiles::PROTOCOLS.contains(&protocol) {
        return profiles::options(protocol).to_vec();
    }
    #[allow(unused_mut)]
    let mut names = config::COMMON_OPTIONS.to_vec();
    #[cfg(feature = "modbus")]
    if protocol.starts_with("modbus") {
        names.extend(modbus::OPTIONS);
        names.extend(memory::OPTIONS);
    }
    #[cfg(feature = "opcua")]
    if protocol == "opcua" {
        names.extend(opcua::OPTIONS);
    }
    #[cfg(feature = "s7")]
    if protocol == "s7" {
        names.extend(s7::OPTIONS);
        names.extend(memory::OPTIONS);
    }
    #[cfg(feature = "melsec")]
    if protocol == "melsec" {
        names.extend(melsec::OPTIONS);
        names.extend(memory::OPTIONS);
    }
    #[cfg(feature = "fins")]
    if protocol == "fins" {
        names.extend(fins::OPTIONS);
        names.extend(memory::OPTIONS);
    }
    #[cfg(feature = "logix")]
    if protocol == "logix" {
        names.extend(logix::OPTIONS);
    }
    #[cfg(feature = "ads")]
    if protocol == "ads" {
        names.extend(ads::OPTIONS);
    }
    #[cfg(feature = "bacnet")]
    if protocol == "bacnet" {
        names.extend(bacnet::OPTIONS);
    }
    #[cfg(feature = "knx")]
    if protocol == "knx" {
        names.extend(knx::OPTIONS);
    }
    #[cfg(feature = "iec104")]
    if protocol == "iec104" {
        names.extend(iec104::OPTIONS);
    }
    #[cfg(feature = "iec61850")]
    if protocol == "iec61850" {
        names.extend(iec61850::OPTIONS);
    }
    #[cfg(feature = "iec61850-goose")]
    if protocol == "iec61850-goose" {
        names.extend(iec61850::goose::OPTIONS);
    }
    #[cfg(feature = "can")]
    if protocol == "can" {
        names.extend(can::OPTIONS);
    }
    #[cfg(feature = "can")]
    if protocol == "j1939" {
        names.extend(can::J1939_OPTIONS);
    }
    #[cfg(feature = "can")]
    if protocol == "canopen" {
        names.extend(can::canopen::OPTIONS);
    }
    #[cfg(feature = "mbus")]
    if protocol == "mbus" {
        names.extend(mbus::OPTIONS);
    }
    let _ = protocol;
    names
}

/// The Cargo feature that builds `protocol` in.
fn feature(protocol: &str) -> &str {
    match protocol {
        "sparkplug-edge" => "sparkplug",
        "j1939" | "canopen" => "can",
        "zigbee2mqtt" | "zwave-js-ui" | "chirpstack" | "ttn" => "mqtt-profiles",
        other => other,
    }
}

/// Build (but do not start) the gateway `spec` describes. `spec.addr` is
/// the device: `host:port` for Modbus TCP, a serial port for RTU, the
/// endpoint URL for OPC UA, the PLC for S7, the device in front of the
/// controller for Logix, the PLC's AMS router for ADS, the BACnet/IP device
/// for BACnet, the level converter's serial port or `tcp://host:port` for
/// M-Bus, the MQTT broker for Sparkplug and the MQTT profiles, and the
/// UDP address (`opc.udp://239.0.0.1:4840`) or broker for OPC UA PubSub.
pub fn create_bridge(spec: BridgeSpec) -> clasp_bridge::Result<Box<dyn Bridge>> {
    let options = spec.options.clone().unwrap_or(serde_json::Value::Null);
    let protocol = ALL
        .iter()
        .copied()
        .find(|p| *p == spec.protocol)
        .ok_or_else(|| {
            BridgeError::Other(format!("{} is not an industrial protocol", spec.protocol))
        })?;
    if !protocols().contains(&protocol) {
        return Err(BridgeError::Other(format!(
            "this build has no {protocol} (feature {})",
            feature(protocol)
        )));
    }
    let name = if spec.id.is_empty() {
        protocol
    } else {
        &spec.id
    };
    match protocol {
        #[cfg(feature = "modbus")]
        "modbus" | "modbus-rtu" => {
            let settings = modbus::Settings::from_options(protocol, &spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let planning = Planning::from_options(&options).map_err(BridgeError::Mapping)?;
            let probe = modbus::ModbusDriver::new(settings.clone());
            let own = [modbus::OPTIONS, memory::OPTIONS].concat();
            let device =
                Device::build(&options, &probe, &own, "/modbus").map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                let modbus = modbus::ModbusDriver::new(settings.clone());
                Ok(Box::new(MemoryDriver::new(modbus, device, planning)?))
            });
            // Says now, not at start, if the points do not place.
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "opcua")]
        "opcua" => {
            let settings = opcua::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let device = Device::build(&options, &opcua::OpcUaSources, opcua::OPTIONS, "/opcua")
                .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(opcua::OpcUaDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "s7")]
        "s7" => {
            let settings =
                s7::Settings::from_options(&spec.addr, &options).map_err(BridgeError::Mapping)?;
            let planning = Planning::from_options(&options).map_err(BridgeError::Mapping)?;
            let probe = s7::S7Driver::new(settings.clone());
            let own = [s7::OPTIONS, memory::OPTIONS].concat();
            let device =
                Device::build(&options, &probe, &own, "/s7").map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                let s7 = s7::S7Driver::new(settings.clone());
                Ok(Box::new(MemoryDriver::new(s7, device, planning)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "melsec")]
        "melsec" => {
            let settings = melsec::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let planning = Planning::from_options(&options).map_err(BridgeError::Mapping)?;
            let probe = melsec::MelsecDriver::new(settings.clone());
            let own = [melsec::OPTIONS, memory::OPTIONS].concat();
            let device =
                Device::build(&options, &probe, &own, "/melsec").map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                let plc = melsec::MelsecDriver::new(settings.clone());
                Ok(Box::new(MemoryDriver::new(plc, device, planning)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "fins")]
        "fins" => {
            let settings =
                fins::Settings::from_options(&spec.addr, &options).map_err(BridgeError::Mapping)?;
            let planning = Planning::from_options(&options).map_err(BridgeError::Mapping)?;
            let probe = fins::FinsDriver::new(settings.clone());
            let own = [fins::OPTIONS, memory::OPTIONS].concat();
            let device =
                Device::build(&options, &probe, &own, "/fins").map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                let plc = fins::FinsDriver::new(settings.clone());
                Ok(Box::new(MemoryDriver::new(plc, device, planning)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "logix")]
        "logix" => {
            let settings = logix::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let device = Device::build(&options, &logix::LogixSources, logix::OPTIONS, "/logix")
                .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(logix::LogixDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "ads")]
        "ads" => {
            let settings =
                ads::Settings::from_options(&spec.addr, &options).map_err(BridgeError::Mapping)?;
            let device = Device::build(&options, &ads::AdsSources, ads::OPTIONS, "/ads")
                .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(ads::AdsDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "iec61850")]
        "iec61850" => {
            let options = iec61850::with_scl_points(&options).map_err(BridgeError::Mapping)?;
            let settings = iec61850::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let device = Device::build(
                &options,
                &iec61850::Iec61850Sources,
                iec61850::OPTIONS,
                "/iec61850",
            )
            .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(iec61850::Iec61850Driver::new(
                    settings.clone(),
                    device,
                )?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "iec61850-goose")]
        "iec61850-goose" => {
            use iec61850::goose;
            let options = goose::with_scl(&options).map_err(BridgeError::Mapping)?;
            let settings = goose::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let device = Device::build(&options, &goose::GooseSources, goose::OPTIONS, "/goose")
                .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(goose::GooseDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "bacnet")]
        "bacnet" => {
            let settings = bacnet::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let device =
                Device::build(&options, &bacnet::BacnetSources, bacnet::OPTIONS, "/bacnet")
                    .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(bacnet::BacnetDriver::new(
                    settings.clone(),
                    device,
                )?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "can")]
        "can" | "j1939" => {
            let (settings, names, ns) = if protocol == "j1939" {
                (
                    can::Settings::j1939_from_options(&spec.addr, &options),
                    can::J1939_OPTIONS,
                    "/j1939",
                )
            } else {
                (
                    can::Settings::from_options(&spec.addr, &options),
                    can::OPTIONS,
                    "/can",
                )
            };
            let settings = settings.map_err(BridgeError::Mapping)?;
            let options = can::with_default_points(&options, &settings);
            let sources = can::CanSources {
                settings: settings.clone(),
            };
            let mut device =
                Device::build(&options, &sources, names, ns).map_err(BridgeError::Mapping)?;
            for point in &mut device.points {
                if point.unit.is_none() {
                    point.unit = can::unit_of(&point.source, &settings);
                }
            }
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(can::CanDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "can")]
        "canopen" => {
            let settings = can::canopen::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let sources = can::canopen::CanopenSources {
                settings: settings.clone(),
            };
            let device = Device::build(&options, &sources, can::canopen::OPTIONS, "/canopen")
                .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(can::canopen::CanopenDriver::new(
                    settings.clone(),
                    device,
                )?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "mbus")]
        "mbus" => {
            let settings =
                mbus::Settings::from_options(&spec.addr, &options).map_err(BridgeError::Mapping)?;
            let options = mbus::with_defaults(&options);
            let mut device = Device::build(&options, &mbus::MbusSources, mbus::OPTIONS, "/mbus")
                .map_err(BridgeError::Mapping)?;
            // A point's unit, unless given, is its quantity's.
            for point in &mut device.points {
                if point.unit.is_none() {
                    point.unit = mbus::unit_of(&point.source);
                }
            }
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(mbus::MbusDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "iec104")]
        "iec104" => {
            let settings = iec104::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            let device =
                Device::build(&options, &iec104::Iec104Sources, iec104::OPTIONS, "/iec104")
                    .map_err(BridgeError::Mapping)?;
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(iec104::Iec104Driver::new(
                    settings.clone(),
                    device,
                )?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "knx")]
        "knx" => {
            let settings =
                knx::Settings::from_options(&spec.addr, &options).map_err(BridgeError::Mapping)?;
            let mut device = Device::build(&options, &knx::KnxSources, knx::OPTIONS, "/knx")
                .map_err(BridgeError::Mapping)?;
            // A point's unit, unless given, is its datapoint type's.
            for point in &mut device.points {
                if point.unit.is_none() {
                    point.unit = knx::unit_of(&point.source);
                }
            }
            let make: bridge::MakeDriver = Box::new(move |device| {
                Ok(Box::new(knx::KnxDriver::new(settings.clone(), device)?))
            });
            make(&device).map_err(BridgeError::Mapping)?;
            Ok(Box::new(IndustrialBridge::new(
                name, protocol, device, make,
            )))
        }
        #[cfg(feature = "sparkplug")]
        "sparkplug" => {
            let settings = sparkplug::Settings::from_options(&spec.id, &spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            Ok(Box::new(sparkplug::SparkplugHost::new(name, settings)))
        }
        #[cfg(feature = "mtconnect")]
        "mtconnect" => {
            let settings = mtconnect::Settings::from_options(&spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            Ok(Box::new(mtconnect::MtConnectGateway::new(name, settings)))
        }
        #[cfg(feature = "opcua-server")]
        "opcua-server" => {
            let settings =
                opcua::server::ServerSettings::from_options(&spec.id, &spec.addr, &options)
                    .map_err(BridgeError::Mapping)?;
            Ok(Box::new(opcua::server::OpcUaServer::new(name, settings)))
        }
        #[cfg(feature = "mqtt-profiles")]
        "zigbee2mqtt" | "zwave-js-ui" | "chirpstack" | "ttn" => Ok(Box::new(
            profiles::create(name, protocol, &spec.id, &spec.addr, &options)
                .map_err(BridgeError::Mapping)?,
        )),
        #[cfg(feature = "opcua-pubsub")]
        "opcua-pubsub" => {
            let settings = pubsub::Settings::from_options(&spec.id, &spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            Ok(Box::new(pubsub::PubSubGateway::new(name, settings)))
        }
        #[cfg(feature = "sparkplug")]
        "sparkplug-edge" => {
            let settings = sparkplug::EdgeSettings::from_options(&spec.id, &spec.addr, &options)
                .map_err(BridgeError::Mapping)?;
            Ok(Box::new(sparkplug::SparkplugEdge::new(name, settings)))
        }
        _ => {
            let _ = (name, options);
            Err(BridgeError::Other(format!("this build has no {protocol}")))
        }
    }
}

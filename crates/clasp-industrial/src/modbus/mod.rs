//! Modbus TCP and RTU, on tokio-modbus.
//!
//! `modbus` talks to a device or gateway over TCP (port 502 unless given),
//! with Modbus TCP framing or, with `framing: "rtu"`, RTU frames over TCP
//! as some serial gateways expect. `modbus-rtu` talks on a serial port.
//!
//! Options, beside the common ones: `unit` (the device's unit id, 1 unless
//! given), `timeout_ms` (1000), `write_multiple` (write one register with
//! function 16 rather than 6), and for a serial port `baud` (19200),
//! `parity` (`even`, `odd` or `none`; `even`), `data_bits` (8) and
//! `stop_bits` (1), the Modbus serial defaults.

mod source;

use async_trait::async_trait;
use serde::Deserialize;
use std::time::Duration;
use tokio_modbus::client::Context;
use tokio_modbus::prelude::{Client, Reader, SlaveContext, Writer};
use tokio_modbus::{ExceptionCode, Slave};

use crate::datatype::Kind;
use crate::driver::DriverError;
use crate::memory::{AreaInfo, Location, Memory, Unit, Written};
pub use source::{parse as parse_source, Source, Table};

/// The options a Modbus bridge reads.
pub const OPTIONS: &[&str] = &[
    "unit",
    "timeout_ms",
    "write_multiple",
    "framing",
    "baud",
    "parity",
    "data_bits",
    "stop_bits",
];

/// What to talk to.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// `host:port`, with Modbus TCP frames, or RTU frames when `rtu`.
    Tcp { addr: String, rtu: bool },
    /// A serial port.
    Serial {
        path: String,
        baud: u32,
        parity: Parity,
        data_bits: u8,
        stop_bits: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parity {
    None,
    Even,
    Odd,
}

/// A Modbus device, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub link: Link,
    pub unit: u8,
    pub timeout: Duration,
    pub write_multiple: bool,
}

#[derive(Deserialize)]
struct Options {
    unit: Option<u8>,
    timeout_ms: Option<u64>,
    #[serde(default)]
    write_multiple: bool,
    framing: Option<String>,
    baud: Option<u32>,
    parity: Option<String>,
    data_bits: Option<u8>,
    stop_bits: Option<u8>,
}

impl Settings {
    /// The settings for `protocol` (`modbus` or `modbus-rtu`) at `addr`
    /// from the bridge's options.
    pub fn from_options(
        protocol: &str,
        addr: &str,
        options: &serde_json::Value,
    ) -> Result<Settings, String> {
        let mine: serde_json::Map<_, _> = options
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| OPTIONS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let o: Options = serde_json::from_value(serde_json::Value::Object(mine))
            .map_err(|e| format!("options: {e}"))?;
        let addr = addr.trim();
        if addr.is_empty() {
            return Err("give the device's address".into());
        }
        let link = match protocol {
            "modbus" => {
                if o.baud.is_some() || o.parity.is_some() {
                    return Err("baud and parity are for modbus-rtu on a serial port".into());
                }
                let rtu = match o.framing.as_deref() {
                    None | Some("tcp") => false,
                    Some("rtu") => true,
                    Some(other) => return Err(format!("framing {other:?} is tcp or rtu")),
                };
                let addr = if addr
                    .rsplit_once(':')
                    .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
                    && !addr.ends_with(']')
                {
                    addr.to_string()
                } else {
                    format!("{addr}:502")
                };
                Link::Tcp { addr, rtu }
            }
            "modbus-rtu" => {
                if o.framing.is_some() {
                    return Err("framing is for modbus over TCP".into());
                }
                let parity = match o.parity.as_deref().map(str::to_ascii_lowercase).as_deref() {
                    None | Some("even") | Some("e") => Parity::Even,
                    Some("odd") | Some("o") => Parity::Odd,
                    Some("none") | Some("n") => Parity::None,
                    Some(other) => return Err(format!("parity {other:?} is even, odd or none")),
                };
                let data_bits = o.data_bits.unwrap_or(8);
                let stop_bits = o.stop_bits.unwrap_or(1);
                if !(7..=8).contains(&data_bits) || !(1..=2).contains(&stop_bits) {
                    return Err("data_bits is 7 or 8, stop_bits 1 or 2".into());
                }
                Link::Serial {
                    path: addr.to_string(),
                    baud: o.baud.unwrap_or(19_200),
                    parity,
                    data_bits,
                    stop_bits,
                }
            }
            other => return Err(format!("{other} is not a Modbus protocol")),
        };
        let timeout = Duration::from_millis(o.timeout_ms.unwrap_or(1000));
        if !(Duration::from_millis(10)..=Duration::from_secs(60)).contains(&timeout) {
            return Err("timeout_ms is from 10 to 60000".into());
        }
        Ok(Settings {
            link,
            unit: o.unit.unwrap_or(1),
            timeout,
            write_multiple: o.write_multiple,
        })
    }
}

/// A Modbus client for the gateway.
pub struct ModbusDriver {
    settings: Settings,
    context: Option<Context>,
    /// Timeouts in a row over TCP with no answer between.
    silent: u32,
}

/// Over TCP, timeouts in a row with no answer from any unit before the
/// connection is taken as gone. Fewer are one unit behind a gateway that
/// does not answer, which must not cut the others off.
const SILENT_BEFORE_RECONNECT: u32 = 3;

impl ModbusDriver {
    pub fn new(settings: Settings) -> ModbusDriver {
        ModbusDriver {
            settings,
            context: None,
            silent: 0,
        }
    }

    fn area_of(unit: u8, table: Table) -> u32 {
        (u32::from(unit) << 8) | table as u32
    }

    fn split(area: u32) -> (u8, Option<Table>) {
        ((area >> 8) as u8, Table::from_code(area & 0xff))
    }

    /// Ready to ask unit `unit`.
    fn context(&mut self, unit: u8) -> Result<&mut Context, DriverError> {
        let context = self
            .context
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))?;
        context.set_slave(Slave(unit));
        Ok(context)
    }

    /// The outcome of a call that may time out, fail on the link, or be
    /// refused by the device.
    fn outcome<T>(
        &mut self,
        unit: u8,
        result: Result<tokio_modbus::Result<T>, tokio::time::error::Elapsed>,
    ) -> Result<T, DriverError> {
        let ms = self.settings.timeout.as_millis();
        if matches!(result, Ok(Ok(_))) {
            self.silent = 0;
        }
        let failed = match result {
            Ok(Ok(Ok(value))) => return Ok(value),
            Ok(Ok(Err(code))) => return Err(DriverError::Device(exception(code))),
            // On a serial line one silent unit does not mean the others are.
            Err(_) if matches!(self.settings.link, Link::Serial { .. }) => {
                return Err(DriverError::Device(format!(
                    "unit {unit} did not answer in {ms} ms"
                )))
            }
            Err(_) if self.silent + 1 < SILENT_BEFORE_RECONNECT => {
                self.silent += 1;
                return Err(DriverError::Device(format!(
                    "unit {unit} did not answer in {ms} ms"
                )));
            }
            Err(_) => format!("no answer in {ms} ms"),
            Ok(Err(e)) => e.to_string(),
        };
        self.context = None;
        self.silent = 0;
        Err(DriverError::Link(failed))
    }
}

fn exception(code: ExceptionCode) -> String {
    format!("exception {}: {}", u8::from(code), code)
}

#[async_trait]
impl Memory for ModbusDriver {
    fn describe(&self) -> String {
        match &self.settings.link {
            Link::Tcp { addr, rtu: false } => format!("modbus {addr} unit {}", self.settings.unit),
            Link::Tcp { addr, rtu: true } => {
                format!("modbus rtu over tcp {addr} unit {}", self.settings.unit)
            }
            Link::Serial { path, baud, .. } => {
                format!("modbus rtu {path} at {baud} unit {}", self.settings.unit)
            }
        }
    }

    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String> {
        let s = source::parse(source)?;
        if (s.table.is_bits() || s.bit.is_some()) && kind != Kind::Bool {
            return Err(format!("{source} holds a bool, not a {}", kind.name()));
        }
        if matches!(kind, Kind::Int8 | Kind::Uint8) {
            return Err(format!(
                "{source} is a 16-bit register: give int16 or uint16, not {}",
                kind.name()
            ));
        }
        let unit = s.unit.unwrap_or(self.settings.unit);
        let location = Location {
            area: Self::area_of(unit, s.table),
            offset: u32::from(s.address),
            bit: s.bit,
        };
        let units = self.area(location.area).units(kind.bytes(), s.bit);
        if location.offset + units > 65_536 {
            return Err(format!(
                "a {} at {source} runs past the last register",
                kind.name()
            ));
        }
        Ok(location)
    }

    fn default_kind(&self, source: &str) -> Result<Kind, String> {
        let s = source::parse(source)?;
        Ok(if s.table.is_bits() || s.bit.is_some() {
            Kind::Bool
        } else {
            Kind::Uint16
        })
    }

    fn area(&self, area: u32) -> AreaInfo {
        let (_, table) = Self::split(area);
        match table {
            Some(Table::Coils) => AreaInfo {
                name: "coils",
                unit: Unit::Bit,
                max_units: 2000,
                readable: true,
                writable: true,
            },
            Some(Table::DiscreteInputs) => AreaInfo {
                name: "discrete inputs",
                unit: Unit::Bit,
                max_units: 2000,
                readable: true,
                writable: false,
            },
            Some(Table::InputRegisters) => AreaInfo {
                name: "input registers",
                unit: Unit::Bytes(2),
                max_units: 125,
                readable: true,
                writable: false,
            },
            Some(Table::HoldingRegisters) | None => AreaInfo {
                name: "holding registers",
                unit: Unit::Bytes(2),
                max_units: 123,
                readable: true,
                writable: true,
            },
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.context = None;
        let slave = Slave(self.settings.unit);
        let timeout = self.settings.timeout.max(Duration::from_secs(3));
        let context = match &self.settings.link {
            Link::Tcp { addr, rtu } => {
                let stream = tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr))
                    .await
                    .map_err(|_| DriverError::Link(format!("{addr} did not answer")))?
                    .map_err(|e| DriverError::Link(format!("{addr}: {e}")))?;
                let _ = stream.set_nodelay(true);
                if *rtu {
                    tokio_modbus::client::rtu::attach_slave(stream, slave)
                } else {
                    tokio_modbus::client::tcp::attach_slave(stream, slave)
                }
            }
            #[cfg(feature = "modbus-rtu")]
            Link::Serial {
                path,
                baud,
                parity,
                data_bits,
                stop_bits,
            } => {
                use tokio_serial::SerialPortBuilderExt;
                let port = tokio_serial::new(path, *baud)
                    .parity(match parity {
                        Parity::None => tokio_serial::Parity::None,
                        Parity::Even => tokio_serial::Parity::Even,
                        Parity::Odd => tokio_serial::Parity::Odd,
                    })
                    .data_bits(if *data_bits == 7 {
                        tokio_serial::DataBits::Seven
                    } else {
                        tokio_serial::DataBits::Eight
                    })
                    .stop_bits(if *stop_bits == 2 {
                        tokio_serial::StopBits::Two
                    } else {
                        tokio_serial::StopBits::One
                    })
                    .open_native_async()
                    .map_err(|e| DriverError::Link(format!("{path}: {e}")))?;
                tokio_modbus::client::rtu::attach_slave(port, slave)
            }
            #[cfg(not(feature = "modbus-rtu"))]
            Link::Serial { .. } => {
                return Err(DriverError::Link(
                    "this build has no serial Modbus (feature modbus-rtu)".into(),
                ))
            }
        };
        self.context = Some(context);
        self.silent = 0;
        Ok(())
    }

    async fn disconnect(&mut self) {
        if let Some(mut context) = self.context.take() {
            let _ = tokio::time::timeout(Duration::from_secs(1), context.disconnect()).await;
        }
    }

    async fn read(&mut self, area: u32, start: u32, count: u32) -> Result<Vec<u8>, DriverError> {
        let (unit, table) = Self::split(area);
        let table = table.ok_or_else(|| DriverError::Device("no such table".into()))?;
        let (start, count) = (start as u16, count as u16);
        let timeout = self.settings.timeout;
        let context = self.context(unit)?;
        match table {
            Table::Coils | Table::DiscreteInputs => {
                let call = async {
                    if table == Table::Coils {
                        context.read_coils(start, count).await
                    } else {
                        context.read_discrete_inputs(start, count).await
                    }
                };
                let result = tokio::time::timeout(timeout, call).await;
                let bits = self.outcome(unit, result)?;
                Ok(bits
                    .into_iter()
                    .take(count as usize)
                    .map(u8::from)
                    .collect())
            }
            Table::InputRegisters | Table::HoldingRegisters => {
                let call = async {
                    if table == Table::HoldingRegisters {
                        context.read_holding_registers(start, count).await
                    } else {
                        context.read_input_registers(start, count).await
                    }
                };
                let result = tokio::time::timeout(timeout, call).await;
                let words = self.outcome(unit, result)?;
                Ok(words.iter().flat_map(|w| w.to_be_bytes()).collect())
            }
        }
    }

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError> {
        let (unit, table) = Self::split(at.area);
        let address = at.offset as u16;
        let timeout = self.settings.timeout;
        let multiple = self.settings.write_multiple;
        let context = self.context(unit)?;
        let result = match (table, data, at.bit) {
            (Some(Table::Coils), Written::Bit(on), _) => {
                tokio::time::timeout(timeout, context.write_single_coil(address, on)).await
            }
            (Some(Table::HoldingRegisters), Written::Bit(on), Some(bit)) => {
                let mask = 1u16 << bit;
                let or = if on { mask } else { 0 };
                tokio::time::timeout(timeout, context.masked_write_register(address, !mask, or))
                    .await
            }
            (Some(Table::HoldingRegisters), Written::Bytes(bytes), None) => {
                let words: Vec<u16> = bytes
                    .chunks(2)
                    .map(|w| u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)]))
                    .collect();
                if words.len() == 1 && !multiple {
                    tokio::time::timeout(timeout, context.write_single_register(address, words[0]))
                        .await
                } else {
                    tokio::time::timeout(timeout, context.write_multiple_registers(address, &words))
                        .await
                }
            }
            _ => {
                return Err(DriverError::Device(
                    "only coils and holding registers are written".into(),
                ))
            }
        };
        self.outcome(unit, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_take_a_port_or_add_502_and_refuse_serial_options_on_tcp() {
        let s = Settings::from_options("modbus", "10.0.0.5", &serde_json::json!({})).unwrap();
        assert_eq!(
            s.link,
            Link::Tcp {
                addr: "10.0.0.5:502".into(),
                rtu: false
            }
        );
        assert_eq!((s.unit, s.timeout), (1, Duration::from_secs(1)));
        let s = Settings::from_options(
            "modbus",
            "plc.local:5020",
            &serde_json::json!({"unit": 3, "framing": "rtu"}),
        )
        .unwrap();
        assert_eq!(
            (s.link, s.unit),
            (
                Link::Tcp {
                    addr: "plc.local:5020".into(),
                    rtu: true
                },
                3
            )
        );
        assert!(Settings::from_options("modbus", "x", &serde_json::json!({"baud": 9600})).is_err());
        let serial = Settings::from_options(
            "modbus-rtu",
            "/dev/ttyUSB0",
            &serde_json::json!({"parity": "none", "baud": 9600}),
        )
        .unwrap();
        assert_eq!(
            serial.link,
            Link::Serial {
                path: "/dev/ttyUSB0".into(),
                baud: 9600,
                parity: Parity::None,
                data_bits: 8,
                stop_bits: 1
            }
        );
    }

    #[test]
    fn a_point_is_placed_in_its_unit_and_table() {
        let driver = ModbusDriver::new(
            Settings::from_options("modbus", "x", &serde_json::json!({"unit": 5})).unwrap(),
        );
        let here = driver.locate("40001", Kind::Float32).unwrap();
        let there = driver.locate("40001@6", Kind::Float32).unwrap();
        assert_ne!(here.area, there.area, "units never share a read");
        assert_eq!(driver.area(here.area).name, "holding registers");
        assert!(driver.locate("00001", Kind::Int16).is_err());
        assert!(driver.locate("465536", Kind::Float32).is_err());
        assert!(
            driver.locate("40001", Kind::Uint8).is_err(),
            "a register is 16 bits"
        );
        assert_eq!(driver.default_kind("10001"), Ok(Kind::Bool));
        assert_eq!(driver.default_kind("40001"), Ok(Kind::Uint16));
        assert_eq!(driver.default_kind("40001.2"), Ok(Kind::Bool));
    }

    async fn timed_out() -> Result<tokio_modbus::Result<()>, tokio::time::error::Elapsed> {
        tokio::time::timeout(Duration::ZERO, std::future::pending()).await
    }

    /// One unit behind a TCP gateway that never answers is that unit's
    /// failure; only timeouts in a row with no answer between drop the
    /// connection.
    #[tokio::test]
    async fn one_silent_unit_over_tcp_does_not_reconnect_the_rest() {
        let settings =
            Settings::from_options("modbus", "10.0.0.5", &serde_json::json!({})).unwrap();
        let mut driver = ModbusDriver::new(settings);
        for _ in 0..10 {
            let silent = driver.outcome(7, timed_out().await);
            assert!(matches!(silent, Err(DriverError::Device(_))), "{silent:?}");
            // Another unit answers between.
            assert!(driver.outcome(1, Ok(Ok(Ok(())))).is_ok());
        }
        assert!(matches!(
            driver.outcome(7, timed_out().await),
            Err(DriverError::Device(_))
        ));
        assert!(matches!(
            driver.outcome(7, timed_out().await),
            Err(DriverError::Device(_))
        ));
        let gone = driver.outcome(7, timed_out().await);
        assert!(matches!(gone, Err(DriverError::Link(_))), "{gone:?}");
    }
}

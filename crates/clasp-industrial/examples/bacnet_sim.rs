//! A BACnet/IP device to try the BACnet gateway on: an air handler,
//! device 1001, at 127.0.0.1:47809 unless an address is given.
//!
//! ```text
//! cargo run -p clasp-industrial --example bacnet_sim --features bacnet [ADDR]
//! clasp bridge -b bacnet --addr 127.0.0.1:47809 -o 'points=[{"name":"supply","source":"AI1"}]'
//! ```
//!
//! Objects: AI1 supply-temp (moves), AI2 return-temp, AI3 spare (out of
//! service), AI4 outdoor-temp (its sensor is faulted), AV1 zone-setpoint (writable, 10 to 30), AV2 fan-speed,
//! BI1 filter-alarm, BO1 fan-run, BV1 occupied, MV1 mode (3 states).

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use bacnet_objects::analog::{AnalogInputObject, AnalogValueObject};
use bacnet_objects::binary::{BinaryInputObject, BinaryOutputObject, BinaryValueObject};
use bacnet_objects::device_identity::{build_database_with_extra, DeviceIdentity};
use bacnet_objects::multistate::MultiStateValueObject;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::server::BACnetServer;
use bacnet_transport::bip::BipTransport;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier, Reliability};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

type Err = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Err> {
    let addr: SocketAddrV4 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:47809".into())
        .parse()?;
    let mut server = start(addr).await?;
    let sensor = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 4)?;
    server
        .set_reliability_local(&sensor, Reliability::OPEN_LOOP)
        .await?;
    println!("bacnet_sim: device 1001 at {addr}");
    let supply = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1)?;
    let mut t = 0f32;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        t += 1.0;
        let value = 13.0 + (t / 10.0).sin() * 1.5;
        let moved = server
            .set_present_value_local(&supply, PropertyValue::Real((value * 10.0).round() / 10.0))
            .await;
        if let Err(e) = moved {
            eprintln!("bacnet_sim: moving the supply temperature: {e}");
        }
    }
    server.stop().await?;
    Ok(())
}

/// The device, serving on `addr`.
pub async fn start(addr: SocketAddrV4) -> Result<BACnetServer<BipTransport>, Err> {
    let identity = DeviceIdentity::new(1001, 999)?;
    let objects: Vec<Box<dyn BACnetObject>> = objects()?;
    let db = build_database_with_extra(&identity, objects)?;
    let server = BACnetServer::generic_builder()
        .device(identity)
        .database(db)
        .transport(BipTransport::new(
            *addr.ip(),
            addr.port(),
            Ipv4Addr::BROADCAST,
        ))
        .build()
        .await?;
    Ok(server)
}

fn objects() -> Result<Vec<Box<dyn BACnetObject>>, Err> {
    let c = EngineeringUnits::DEGREES_CELSIUS;
    let mut supply = AnalogInputObject::new(1, "supply-temp", c)?;
    supply.set_present_value(13.0);
    let mut ret = AnalogInputObject::new(2, "return-temp", c)?;
    ret.set_present_value(24.0);
    let mut spare = AnalogInputObject::new(3, "spare", c)?;
    spare.set_present_value(0.0);
    let mut sensor = AnalogInputObject::new(4, "outdoor-temp", c)?;
    sensor.set_present_value(-40.0);
    let mut setpoint = AnalogValueObject::new(1, "zone-setpoint", c)?;
    setpoint.set_relinquish_default(21.5)?;
    setpoint.set_min_pres_value(10.0);
    setpoint.set_max_pres_value(30.0);
    let mut fan = AnalogValueObject::new(2, "fan-speed", EngineeringUnits::PERCENT)?;
    fan.set_relinquish_default(60.0)?;
    let mode = MultiStateValueObject::new(1, "mode", 3)?;
    let mut objects: Vec<Box<dyn BACnetObject>> = vec![
        Box::new(supply),
        Box::new(ret),
        Box::new(spare),
        Box::new(sensor),
        Box::new(setpoint),
        Box::new(fan),
        Box::new(BinaryInputObject::new(1, "filter-alarm")?),
        Box::new(BinaryOutputObject::new(1, "fan-run")?),
        Box::new(BinaryValueObject::new(1, "occupied")?),
        Box::new(mode),
    ];
    // The spare input is out of service.
    let spare = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 3)?;
    if let Some(o) = objects.iter_mut().find(|o| o.object_identifier() == spare) {
        let _ = o.write_property(
            PropertyIdentifier::OUT_OF_SERVICE,
            None,
            PropertyValue::Boolean(true),
            None,
        );
    }
    Ok(objects)
}

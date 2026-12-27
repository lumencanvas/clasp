//! An OPC UA server to try the gateway on, without a PLC.
//!
//! ```sh
//! cargo run -p clasp-industrial --example opcua_sim -- 127.0.0.1 4841
//! ```
//!
//! It offers an open endpoint and a Basic256Sha256 SignAndEncrypt one,
//! anonymous sign in, and trusts every client certificate. Its own
//! certificate is kept in `pki-sim` under the working directory, so a
//! restart keeps it. Under the namespace `urn:clasp:sim`, in `Line1`:
//!
//! - `Counter`, a UInt32 one more each second;
//! - `Temp`, a Double swinging between 18 and 26;
//! - `Level`, a Float percent rising and falling;
//! - `Running`, a Boolean following `Run`;
//! - `Door`, a Boolean open every other 15 s;
//! - `Mode`, the String `auto`;
//! - `Run`, a writable Boolean, on at start;
//! - `SP`, a writable UInt16 setpoint, 500 at start;
//! - `Motor`, an object holding `Speed`, a Double near `SP` while `Run`
//!   is on.
//!
//! `Temp` and `Level` carry their unit and range (EngineeringUnits and
//! EURange), as analog items do on a real server, so looking through the
//! server for points fills them in. Sources are then
//! `nsu=urn:clasp:sim;s=Temp` and so on.

use std::time::{Duration, Instant};
use ua::nodes::{NodeType, ObjectBuilder, Variable, VariableBuilder};
use ua::server::diagnostics::NamespaceMetadata;
use ua::server::node_manager::memory::{simple_node_manager, SimpleNodeManager};
use ua::server::{ServerBuilder, ServerEndpoint, ANONYMOUS_USER_TOKEN_ID};
use ua::types::{
    DataEncoding, DataTypeId, DataValue, EUInformation, ExtensionObject, LocalizedText, NodeId,
    NumericRange, ObjectTypeId, Range, TimestampsToReturn, VariableTypeId, Variant,
};

const NS: &str = "urn:clasp:sim";

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "127.0.0.1".into());
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(4841);
    let anonymous = [ANONYMOUS_USER_TOKEN_ID.to_string()];
    let (server, handle) = ServerBuilder::new()
        .application_name("CLASP OPC UA simulator")
        .application_uri("urn:clasp:sim:server")
        .host(host.clone())
        .port(port)
        .pki_dir("pki-sim")
        .create_sample_keypair(true)
        .trust_client_certs(true)
        .add_endpoint("none", ServerEndpoint::new_none("/", &anonymous))
        .add_endpoint(
            "secure",
            ServerEndpoint::new_basic256sha256_sign_encrypt("/", &anonymous),
        )
        .discovery_urls(vec!["/".to_owned()])
        .with_node_manager(simple_node_manager(
            NamespaceMetadata {
                namespace_uri: NS.into(),
                ..Default::default()
            },
            "sim",
        ))
        .build()
        .expect("the server builds");
    let manager = handle
        .node_managers()
        .get_of_type::<SimpleNodeManager>()
        .expect("a simple node manager");
    let ns = handle.get_namespace_index(NS).expect("the namespace");
    let id = move |name: &str| NodeId::new(ns, name);
    {
        let space = manager.address_space();
        let mut space = space.write();
        let line = id("Line1");
        space.add_folder(&line, "Line1", "Line1", &NodeId::objects_folder_id());
        space.add_variables(
            vec![
                Variable::new(&id("Counter"), "Counter", "Counter", 0u32),
                Variable::new(&id("Temp"), "Temp", "Temp", 22.0f64),
                Variable::new(&id("Level"), "Level", "Level", 50.0f32),
                Variable::new(&id("Running"), "Running", "Running", true),
                Variable::new(&id("Door"), "Door", "Door", false),
                Variable::new(&id("Mode"), "Mode", "Mode", "auto"),
            ],
            &line,
        );
        VariableBuilder::new(&id("Run"), "Run", "Run")
            .value(true)
            .data_type(DataTypeId::Boolean)
            .writable()
            .organized_by(line.clone())
            .insert(&mut *space);
        VariableBuilder::new(&id("SP"), "SP", "SP")
            .value(500u16)
            .data_type(DataTypeId::UInt16)
            .writable()
            .organized_by(line.clone())
            .insert(&mut *space);
        // A unit and range on the analog values, as properties.
        for (name, unit, low, high) in [("Temp", "\u{b0}C", 0.0, 50.0), ("Level", "%", 0.0, 100.0)]
        {
            VariableBuilder::new(&id(&format!("{name}.EURange")), "EURange", "EURange")
                .value(Variant::ExtensionObject(ExtensionObject::from_message(
                    Range { low, high },
                )))
                .data_type(DataTypeId::Range)
                .property_of(id(name))
                .has_type_definition(VariableTypeId::PropertyType)
                .insert(&mut *space);
            VariableBuilder::new(
                &id(&format!("{name}.EngineeringUnits")),
                "EngineeringUnits",
                "EngineeringUnits",
            )
            .value(Variant::ExtensionObject(ExtensionObject::from_message(
                EUInformation {
                    namespace_uri: "http://www.opcfoundation.org/UA/units/un/cefact".into(),
                    unit_id: -1,
                    display_name: LocalizedText::new("", unit),
                    description: LocalizedText::null(),
                },
            )))
            .data_type(DataTypeId::EUInformation)
            .property_of(id(name))
            .has_type_definition(VariableTypeId::PropertyType)
            .insert(&mut *space);
        }
        ObjectBuilder::new(&id("Motor"), "Motor", "Motor")
            .organized_by(line.clone())
            .has_type_definition(ObjectTypeId::BaseObjectType)
            .insert(&mut *space);
        VariableBuilder::new(&id("Speed"), "Speed", "Speed")
            .value(0.0f64)
            .data_type(DataTypeId::Double)
            .component_of(id("Motor"))
            .has_type_definition(VariableTypeId::BaseDataVariableType)
            .insert(&mut *space);
    }
    println!("OPC UA simulator on opc.tcp://{host}:{port}/, namespace {NS}");

    let ticker = {
        let handle = handle.clone();
        tokio::spawn(async move {
            let start = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(250));
            let mut last = (false, 0u16);
            loop {
                tick.tick().await;
                let t = start.elapsed().as_secs_f64();
                let (run, sp) = {
                    let space = manager.address_space();
                    let space = space.read();
                    let value = |name: &str| match space.find(&id(name)) {
                        Some(NodeType::Variable(v)) => {
                            v.value(
                                TimestampsToReturn::Neither,
                                &NumericRange::None,
                                &DataEncoding::Binary,
                                0.0,
                            )
                            .value
                        }
                        _ => None,
                    };
                    let run = matches!(value("Run"), Some(Variant::Boolean(true)));
                    let sp = match value("SP") {
                        Some(Variant::UInt16(n)) => n,
                        _ => 0,
                    };
                    (run, sp)
                };
                if (run, sp) != last {
                    println!("run {run}, setpoint {sp}");
                    last = (run, sp);
                }
                let temp = 22.0 + 4.0 * (t / 20.0).sin();
                let level = 50.0 + 45.0 * (t / 60.0).sin();
                let values = [
                    (id("Counter"), Variant::UInt32(t as u32)),
                    (id("Temp"), Variant::Double((temp * 100.0).round() / 100.0)),
                    (
                        id("Level"),
                        Variant::Float(((level * 10.0).round() / 10.0) as f32),
                    ),
                    (id("Running"), Variant::Boolean(run)),
                    (id("Door"), Variant::Boolean((t as u64 / 15) % 2 == 1)),
                    // The motor runs near its setpoint while Run is on.
                    (
                        id("Speed"),
                        Variant::Double(if run {
                            (f64::from(sp) + 3.0 * (t * 1.7).sin()).round()
                        } else {
                            0.0
                        }),
                    ),
                ];
                let _ = manager.set_values(
                    handle.subscriptions(),
                    values
                        .iter()
                        .map(|(node, v)| (node, None, DataValue::new_now(v.clone()))),
                );
            }
        })
    };
    let _ = server.run().await;
    ticker.abort();
}

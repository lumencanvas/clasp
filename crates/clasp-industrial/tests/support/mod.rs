//! An OPC UA server in this process for the gateway's tests: a few nodes
//! under the folder `Line1`, an analog item with its unit and range, and
//! an object with a component.

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;
use tokio::task::JoinHandle;
use ua::nodes::{ObjectBuilder, Variable, VariableBuilder};
use ua::server::diagnostics::NamespaceMetadata;
use ua::server::node_manager::memory::{simple_node_manager, SimpleNodeManager};
use ua::server::{
    ServerBuilder, ServerEndpoint, ServerHandle, ServerUserToken, ANONYMOUS_USER_TOKEN_ID,
};
use ua::types::{
    DataTypeId, DataValue, EUInformation, ExtensionObject, LocalizedText, NodeId, ObjectTypeId,
    Range, VariableTypeId, Variant,
};

pub const NS: &str = "urn:clasp:test:plant";

/// An OPC UA server with a few nodes under `Line1`.
pub struct Plant {
    handle: ServerHandle,
    manager: Arc<SimpleNodeManager>,
    pub ns: u16,
    task: JoinHandle<()>,
}

impl Plant {
    pub fn start(port: u16, pki: &Path, secure: bool) -> Plant {
        let tokens = [ANONYMOUS_USER_TOKEN_ID.to_string(), "op".to_string()];
        let mut builder = ServerBuilder::new()
            .application_name("clasp test plant")
            .application_uri("urn:clasp:test:plant-server")
            .host("127.0.0.1")
            .port(port)
            .pki_dir(pki)
            .create_sample_keypair(true)
            .trust_client_certs(true)
            .add_user_token("op", ServerUserToken::user_pass("op", "open-sesame"))
            .add_endpoint("none", ServerEndpoint::new_none("/", &tokens))
            .discovery_urls(vec!["/".to_owned()])
            .with_node_manager(simple_node_manager(
                NamespaceMetadata {
                    namespace_uri: NS.into(),
                    ..Default::default()
                },
                "plant",
            ));
        if secure {
            builder = builder.add_endpoint(
                "secure",
                ServerEndpoint::new_basic256sha256_sign_encrypt("/", &tokens),
            );
        }
        let (server, handle) = builder.build().unwrap();
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .unwrap();
        let ns = handle.get_namespace_index(NS).unwrap();
        {
            let space = manager.address_space();
            let mut space = space.write();
            let line = NodeId::new(ns, "Line1");
            space.add_folder(&line, "Line1", "Line1", &NodeId::objects_folder_id());
            let id = |name: &str| NodeId::new(ns, name);
            space.add_variables(
                vec![
                    Variable::new(&id("Temp"), "Temp", "Temp", 21.5f32),
                    Variable::new(&id("Name"), "Name", "Name", "press-1"),
                ],
                &line,
            );
            VariableBuilder::new(&id("SP"), "SP", "SP")
                .value(500u16)
                .data_type(DataTypeId::UInt16)
                .writable()
                .organized_by(line.clone())
                .insert(&mut *space);
            VariableBuilder::new(&id("Run"), "Run", "Run")
                .value(true)
                .data_type(DataTypeId::Boolean)
                .writable()
                .organized_by(line.clone())
                .insert(&mut *space);
            // Temp is an analog item: its unit and range are properties.
            VariableBuilder::new(&id("Temp.EURange"), "EURange", "EURange")
                .value(Variant::ExtensionObject(ExtensionObject::from_message(
                    Range {
                        low: 0.0,
                        high: 100.0,
                    },
                )))
                .data_type(DataTypeId::Range)
                .property_of(id("Temp"))
                .has_type_definition(VariableTypeId::PropertyType)
                .insert(&mut *space);
            VariableBuilder::new(&id("Temp.Units"), "EngineeringUnits", "EngineeringUnits")
                .value(Variant::ExtensionObject(ExtensionObject::from_message(
                    EUInformation {
                        namespace_uri: "http://www.opcfoundation.org/UA/units/un/cefact".into(),
                        unit_id: 4408652,
                        display_name: LocalizedText::new("", "\u{b0}C"),
                        description: LocalizedText::new("", "degree Celsius"),
                    },
                )))
                .data_type(DataTypeId::EUInformation)
                .property_of(id("Temp"))
                .has_type_definition(VariableTypeId::PropertyType)
                .insert(&mut *space);
            ObjectBuilder::new(&id("Motor"), "Motor", "Motor")
                .organized_by(line.clone())
                .has_type_definition(ObjectTypeId::BaseObjectType)
                .insert(&mut *space);
            VariableBuilder::new(&id("Motor.Speed"), "Speed", "Speed")
                .value(1450.0f64)
                .data_type(DataTypeId::Double)
                .component_of(id("Motor"))
                .has_type_definition(VariableTypeId::BaseDataVariableType)
                .insert(&mut *space);
        }
        let task = tokio::spawn(async move {
            let _ = server.run().await;
        });
        Plant {
            handle,
            manager,
            ns,
            task,
        }
    }

    pub fn set(&self, name: &str, value: DataValue) {
        self.manager
            .set_value(
                self.handle.subscriptions(),
                &NodeId::new(self.ns, name),
                None,
                value,
            )
            .unwrap();
    }

    pub async fn stop(self) {
        self.handle.cancel();
        let _ = self.task.await;
    }
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Wait until something listens on `port`, at most 5 seconds.
pub async fn listening(port: u16) {
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("nothing listens on port {port}");
}

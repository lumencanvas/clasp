//! Looking through an industrial device for points, for the app's Browse:
//! an OPC UA server's nodes, a Logix controller's tags. A look connects to
//! the device with the settings the app's form has, so a wrong address or
//! password shows before anything is saved. It runs as a task of its own
//! and answers by its request id, so a slow device holds up no other
//! request.

use std::time::Duration;

use crate::Response;

/// The longest one look may take, connecting included.
const MOST: Duration = Duration::from_secs(30);

/// What a `browse` request asks.
pub struct Ask {
    pub request_id: Option<String>,
    pub protocol: String,
    pub addr: String,
    pub options: Option<serde_json::Value>,
    pub at: Option<String>,
}

/// The answer to `ask`: `clasp_industrial::Browsed` as the data, or why
/// not.
pub async fn answer(ask: Ask) -> Response {
    let request_id = ask.request_id.clone();
    match tokio::time::timeout(MOST, look(ask)).await {
        Ok(Ok(data)) => Response::Ok { data, request_id },
        Ok(Err(message)) => Response::Error {
            message,
            bridge_id: None,
            request_id,
        },
        Err(_) => Response::Error {
            message: format!("the device did not answer within {} s", MOST.as_secs()),
            bridge_id: None,
            request_id,
        },
    }
}

#[cfg(feature = "industrial")]
async fn look(ask: Ask) -> Result<serde_json::Value, String> {
    let spec = clasp_bridge::BridgeSpec {
        id: "browse".into(),
        protocol: ask.protocol,
        addr: ask.addr,
        options: ask.options,
        ..Default::default()
    };
    let found = clasp_industrial::browse(&spec, ask.at.as_deref()).await?;
    serde_json::to_value(found).map_err(|e| e.to_string())
}

#[cfg(not(feature = "industrial"))]
async fn look(ask: Ask) -> Result<serde_json::Value, String> {
    let _ = (ask.addr, ask.options, ask.at);
    Err(format!(
        "this build of the bridge service has no industrial protocols, so {} cannot be looked through",
        ask.protocol
    ))
}

#[cfg(all(test, feature = "logix"))]
mod tests {
    use super::*;
    use enip::server::{Controller, Server};

    fn ask(protocol: &str, addr: String, at: Option<&str>) -> Ask {
        Ask {
            request_id: Some("r1".into()),
            protocol: protocol.into(),
            addr,
            options: None,
            at: at.map(String::from),
        }
    }

    #[tokio::test]
    async fn a_controller_is_looked_through_by_request() {
        let plc = Controller::new();
        plc.add("Speed", enip::Value::Real(12.5)).unwrap();
        let server = Server::bind("127.0.0.1:0", plc).await.unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let task = tokio::spawn(server.run());

        match answer(ask("logix", addr.clone(), None)).await {
            Response::Ok { data, request_id } => {
                assert_eq!(request_id.as_deref(), Some("r1"));
                assert_eq!(data["found"][0]["source"], "Speed");
                assert_eq!(data["found"][0]["value"], 12.5);
            }
            other => panic!("{other:?}"),
        }
        match answer(ask("logix", addr, Some("Nothing"))).await {
            Response::Error {
                message,
                request_id,
                ..
            } => {
                assert_eq!(request_id.as_deref(), Some("r1"));
                assert!(message.contains("no tag"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        match answer(ask("modbus", "127.0.0.1:1".into(), None)).await {
            Response::Error { message, .. } => {
                assert!(message.contains("cannot be looked through"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        task.abort();
    }
}

//! An OPC UA server as a CLASP bridge: the params under its namespace,
//! served as variables to SCADA, HMIs and historians.
//!
//! The bridge listens at its address (a host and port; port 4840 when left
//! out, and every interface for an empty host, as in `:4840`; the hosts
//! give `127.0.0.1:4840` when there is no address) and serves every param
//! under its namespace as it comes, typed by its value. Clients read, browse and subscribe; with `writes`
//! on, a client's write goes to the router as a SET, and the variable
//! holds it. A gateway's quality beside the params becomes their status
//! codes, so a PLC read through CLASP is served as Bad or Uncertain when
//! it is.
//!
//! The server says how it is at `<namespace>/_opcua-server/<name>/_status`:
//! the namespace it serves is often a gateway's, whose `_status` stays the
//! gateway's own.
//!
//! Security is `none`, one open endpoint for anonymous clients, or
//! `encrypt`: Basic256Sha256 and Aes256Sha256RsaPss, signed and encrypted,
//! with a username and password if given. A client's certificate must be
//! moved from `<pki_dir>/rejected/certs` to `<pki_dir>/trusted/certs`
//! unless `trust_clients` is on.

mod settings;
mod space;

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use clasp_core::{BundleMessage, Message, SetMessage, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};
use ua::server::diagnostics::NamespaceMetadata;
use ua::server::node_manager::memory::{simple_node_manager, SimpleNodeManager};
use ua::server::{
    ServerBuilder, ServerEndpoint, ServerHandle, ServerUserToken, ANONYMOUS_USER_TOKEN_ID,
};

pub use settings::{Security, ServerSettings, OPTIONS, PORT};

use crate::engine::status::{served_status, Status};
use space::{Space, Wrote};

/// The token id of the one user.
const USER: &str = "user";

/// The OPC UA server bridge.
pub struct OpcUaServer {
    config: BridgeConfig,
    settings: Arc<ServerSettings>,
    values: Option<mpsc::Sender<(String, Value)>>,
    task: Option<JoinHandle<()>>,
    /// To stop the server should its task not end in time.
    handle: Option<ServerHandle>,
}

impl OpcUaServer {
    pub fn new(name: &str, settings: ServerSettings) -> OpcUaServer {
        OpcUaServer {
            config: BridgeConfig {
                name: name.to_string(),
                protocol: "opcua-server".to_string(),
                bidirectional: true,
                options: HashMap::new(),
            },
            settings: Arc::new(settings),
            values: None,
            task: None,
            handle: None,
        }
    }

    pub fn settings(&self) -> &ServerSettings {
        &self.settings
    }
}

/// The server, built from `settings`, with its handle.
fn build(
    name: &str,
    settings: &ServerSettings,
) -> std::result::Result<(ua::server::Server, ServerHandle), String> {
    let tokens = [if settings.user.is_some() {
        USER.to_string()
    } else {
        ANONYMOUS_USER_TOKEN_ID.to_string()
    }];
    // The host goes into the endpoints' URLs, where IPv6 takes brackets.
    let host = if settings.endpoint_host.contains(':') {
        format!("[{}]", settings.endpoint_host)
    } else {
        settings.endpoint_host.clone()
    };
    let mut builder = ServerBuilder::new()
        .application_name(format!("CLASP {name}"))
        .application_uri(format!("urn:clasp:opcua-server:{name}"))
        .product_uri("urn:clasp")
        .host(host)
        .port(settings.port)
        .pki_dir(&settings.pki_dir)
        .create_sample_keypair(true)
        .trust_client_certs(settings.trust_clients)
        .discovery_urls(vec!["/".to_owned()])
        .with_node_manager(simple_node_manager(
            NamespaceMetadata {
                namespace_uri: settings.namespace_uri.clone(),
                ..Default::default()
            },
            "clasp",
        ));
    if let Some((user, password)) = &settings.user {
        builder = builder.add_user_token(USER, ServerUserToken::user_pass(user, password));
    }
    builder = match settings.security {
        Security::None => builder.add_endpoint("none", ServerEndpoint::new_none("/", &tokens)),
        Security::Encrypt => builder
            .add_endpoint(
                "basic256sha256",
                ServerEndpoint::new_basic256sha256_sign_encrypt("/", &tokens),
            )
            .add_endpoint(
                "aes256sha256rsapss",
                ServerEndpoint::new_aes256_sha256_rsapss_sign_encrypt("/", &tokens),
            ),
    };
    builder.build()
}

#[async_trait]
impl Bridge for OpcUaServer {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if self.is_running() {
            return Err(BridgeError::Other("already running".into()));
        }
        let settings = Arc::clone(&self.settings);
        let listener = TcpListener::bind((settings.host.as_str(), settings.port))
            .await
            .map_err(|e| {
                BridgeError::Other(format!(
                    "cannot listen on {}:{}: {e}",
                    settings.host, settings.port
                ))
            })?;
        let (server, handle) = build(&self.config.name, &settings).map_err(BridgeError::Other)?;
        let manager = handle
            .node_managers()
            .get_of_type::<SimpleNodeManager>()
            .ok_or_else(|| BridgeError::Other("the server has no node manager".into()))?;
        let ns = handle
            .get_namespace_index(&settings.namespace_uri)
            .ok_or_else(|| BridgeError::Other("the server has no namespace".into()))?;
        // Bounded: a client writing faster than the router takes it is
        // told the server is busy.
        let (wrote, wrote_inbox) = mpsc::channel(1024);
        let space = Space::new(
            manager,
            Arc::clone(handle.subscriptions()),
            ns,
            &settings.namespace,
            settings.writes,
            wrote,
        );
        let server_task = tokio::spawn(server.run_with(listener));
        info!(
            "{}: serving {} at {}",
            self.config.name,
            settings.namespace,
            settings.url()
        );
        if settings.writes && settings.user.is_none() && !loopback(&settings.host) {
            warn!(
                "{}: any client that reaches {} may write the params under {}",
                self.config.name,
                settings.url(),
                settings.namespace
            );
        }
        self.handle = Some(handle.clone());
        let (events, receiver) = mpsc::channel(256);
        let (values, inbox) = mpsc::channel(1024);
        let mut status = Status::unpolled(target(&settings), 0);
        status.set("up", None);
        let status_at = served_status(&settings.namespace, "opcua-server", &self.config.name);
        let serve = Serve {
            status_at,
            settings,
            events,
            space,
            status,
            pending: Vec::new(),
        };
        self.values = Some(values);
        self.task = Some(tokio::spawn(serve.run(
            inbox,
            wrote_inbox,
            server_task,
            handle,
        )));
        Ok(receiver)
    }

    async fn stop(&mut self) -> Result<()> {
        self.values = None;
        let handle = self.handle.take();
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout(Duration::from_secs(6), &mut task)
                .await
                .is_err()
            {
                // The task owns the server: stop it as well, or it would
                // keep the port and go on serving what it last had.
                if let Some(handle) = &handle {
                    handle.cancel();
                }
                task.abort();
            }
        }
        Ok(())
    }

    async fn send(&self, message: Message) -> Result<()> {
        let Some(values) = &self.values else {
            return Err(BridgeError::Send("the OPC UA server is not running".into()));
        };
        let mut sets = Vec::new();
        collect(message, &mut sets);
        for set in sets {
            values
                .send(set)
                .await
                .map_err(|_| BridgeError::Send("the OPC UA server has stopped".into()))?;
        }
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn namespace(&self) -> &str {
        &self.settings.namespace
    }
}

/// The values in a message from the router, a bundle's included.
fn collect(message: Message, out: &mut Vec<(String, Value)>) {
    match message {
        Message::Set(set) => out.push((set.address, set.value)),
        // An event or stream with no value says nothing of the param:
        // only a SET clears one.
        Message::Publish(publish) => match publish.value.or(publish.payload) {
            None | Some(Value::Null) => {}
            Some(value) => out.push((publish.address, value)),
        },
        Message::Bundle(bundle) => {
            for message in bundle.messages {
                collect(message, out);
            }
        }
        _ => {}
    }
}

/// Whether `host` is this computer only.
fn loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn target(settings: &ServerSettings) -> String {
    format!("opcua server {} at {}", settings.namespace, settings.url())
}

/// What runs while the server does.
struct Serve {
    /// Where the server says its own status.
    status_at: String,
    settings: Arc<ServerSettings>,
    events: mpsc::Sender<BridgeEvent>,
    space: Space,
    status: Status,
    /// Values for the router: clients' writes, and the status.
    pending: Vec<(String, Value)>,
}

impl Serve {
    async fn run(
        mut self,
        mut inbox: mpsc::Receiver<(String, Value)>,
        mut wrote: mpsc::Receiver<Wrote>,
        mut server: JoinHandle<std::result::Result<(), String>>,
        handle: ServerHandle,
    ) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        self.flush().await;
        loop {
            tokio::select! {
                value = inbox.recv() => match value {
                    Some(first) => {
                        let mut values = vec![first];
                        // Take what else has come, so a burst is served together.
                        while values.len() < 1024 {
                            let Ok(next) = inbox.try_recv() else { break };
                            values.push(next);
                        }
                        self.space.take(values);
                    }
                    None => break,
                },
                Some(wrote) = wrote.recv() => match wrote {
                    Wrote::Value(address, value) => self.wrote(address, value),
                    Wrote::Refused(address, why) => {
                        let name = self.name(&address);
                        debug!("{}: refused a client's write to {name}: {why}", self.status.target);
                        self.status.wrote(&name, &Value::Null, Some(why));
                    }
                },
                ended = &mut server => {
                    // Ended by itself: the bridge ends with it, so its host
                    // starts it again.
                    let why = match ended {
                        Ok(Ok(())) => "the server stopped".to_string(),
                        Ok(Err(e)) => e,
                        Err(e) => e.to_string(),
                    };
                    warn!("{}: {why}", self.status.target);
                    self.status.set("down", Some(why));
                    self.flush().await;
                    return;
                }
                _ = tick.tick() => {}
            }
            self.flush().await;
        }
        handle.cancel();
        if tokio::time::timeout(Duration::from_secs(3), &mut server)
            .await
            .is_err()
        {
            server.abort();
        }
        self.status.set("stopped", None);
        self.flush().await;
    }

    /// A param's address under the namespace.
    fn name(&self, address: &str) -> String {
        address
            .strip_prefix(self.settings.namespace.as_str())
            .unwrap_or(address)
            .trim_start_matches('/')
            .to_string()
    }

    /// A client's write, checked by the server: to the router, and held.
    fn wrote(&mut self, address: String, value: Value) {
        let name = self.name(&address);
        info!("{}: a client wrote {name} = {value:?}", self.status.target);
        self.status.wrote(&name, &value, None);
        self.space.written(&address, value.clone());
        self.pending.push((address, value));
    }

    /// Send the status if due, and what waits for the router.
    async fn flush(&mut self) {
        self.status.points = self.space.len();
        self.status.extra = vec![("endpoint", Value::String(self.settings.url()))];
        if let Some(status) = self.status.due(Instant::now()) {
            self.pending.push((self.status_at.clone(), status));
        }
        let mut sets: Vec<Message> = std::mem::take(&mut self.pending)
            .into_iter()
            .map(|(address, value)| {
                Message::Set(SetMessage {
                    address,
                    value,
                    revision: None,
                    lock: false,
                    unlock: false,
                    ttl: None,
                })
            })
            .collect();
        let message = match sets.len() {
            0 => return,
            1 => sets.remove(0),
            _ => Message::Bundle(BundleMessage {
                timestamp: None,
                messages: sets,
            }),
        };
        if self
            .events
            .send(BridgeEvent::ToClasp(Box::new(message)))
            .await
            .is_err()
        {
            debug!("{}: nobody takes the server's events", self.status.target);
        }
    }
}

//! CLASP Bridge Service
//!
//! A JSON-RPC style service that can be spawned by Electron to manage protocol bridges.
//! Communicates via stdin/stdout with JSON messages.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use clasp_bridge::{Bridge, BridgeEvent};
use clasp_core::Value;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, RwLock};
use tracing::{debug, error, info};
use uuid::Uuid;

mod browse;
mod midi_ports;
mod output;
mod release;
mod scl_points;
mod signals;

/// Request from Electron
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Request {
    #[serde(rename = "create_bridge")]
    CreateBridge {
        id: Option<String>,
        source: String,
        source_addr: String,
        target: String,
        target_addr: String,
        #[serde(default)]
        config: Option<serde_json::Value>,
    },
    #[serde(rename = "delete_bridge")]
    DeleteBridge { id: String },
    #[serde(rename = "list_bridges")]
    ListBridges,
    #[serde(rename = "get_diagnostics")]
    GetDiagnostics { bridge_id: Option<String> },
    #[serde(rename = "health_check")]
    HealthCheck,
    #[serde(rename = "send_signal")]
    SendSignal {
        bridge_id: String,
        address: String,
        value: serde_json::Value,
        /// A value the router held from before, not a write.
        #[serde(default)]
        held: bool,
        /// Given back in the reply, so the caller can tell which signal it
        /// is about.
        #[serde(default)]
        request_id: Option<String>,
    },
    #[serde(rename = "list_midi_ports")]
    ListMidiPorts {
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Look through an industrial device for points (OPC UA, Logix).
    /// Answered on its own, by `request_id`, when the look is done.
    #[serde(rename = "browse")]
    Browse {
        #[serde(default)]
        request_id: Option<String>,
        protocol: String,
        addr: String,
        #[serde(default)]
        options: Option<serde_json::Value>,
        /// Where to look: a node id, a tag; the device's top when absent.
        #[serde(default)]
        at: Option<String>,
    },
    /// The points an IED's SCL file gives (IEC 61850), for the app's
    /// points table: its MMS points, or with protocol `iec61850-goose` its
    /// GOOSE data sets' members.
    #[serde(rename = "scl_points")]
    SclPoints {
        #[serde(default)]
        request_id: Option<String>,
        scl: String,
        #[serde(default)]
        ied: Option<String>,
        #[serde(default)]
        protocol: Option<String>,
    },
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "shutdown")]
    Shutdown,
}

/// Response to Electron
#[derive(Debug, Serialize)]
#[serde(tag = "type")]
enum Response {
    #[serde(rename = "ok")]
    Ok {
        data: serde_json::Value,
        /// The `request_id` of the request this answers (send_signal,
        /// list_midi_ports), if it had one.
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// `bridge_id` is set when the request was for one bridge: a
    /// create_bridge that failed names the bridge it was creating, so the
    /// app can show the error on that connection.
    #[serde(rename = "error")]
    Error {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        bridge_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    #[serde(rename = "signal")]
    Signal {
        bridge_id: String,
        address: String,
        value: serde_json::Value,
        /// "event" or "stream" for a published signal; absent for a SET.
        #[serde(skip_serializing_if = "Option::is_none")]
        signal_type: Option<&'static str>,
    },
    #[serde(rename = "bridge_event")]
    BridgeEvent {
        bridge_id: String,
        event: String,
        data: Option<String>,
    },
    /// Sent once at startup. `protocols` lists the bridge protocols this
    /// build includes, so the app can offer only those.
    #[serde(rename = "ready")]
    Ready { protocols: Vec<&'static str> },
}

impl Response {
    fn ok(data: serde_json::Value) -> Self {
        Self::Ok {
            data,
            request_id: None,
        }
    }

    fn error(message: String, bridge_id: Option<String>) -> Self {
        Self::Error {
            message,
            bridge_id,
            request_id: None,
        }
    }
}

/// Bridge info for listing
#[derive(Debug, Clone, Serialize)]
struct BridgeInfo {
    id: String,
    source: String,
    source_addr: String,
    target: String,
    target_addr: String,
    active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_error: Option<String>,
    messages_sent: u64,
    messages_received: u64,
}

/// Detailed diagnostics for a bridge
#[derive(Debug, Clone, Serialize)]
struct BridgeDiagnostics {
    id: String,
    protocol: String,
    status: BridgeStatus,
    config: serde_json::Value,
    metrics: BridgeMetrics,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_activity: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recent_errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
enum BridgeStatus {
    Starting,
    Running,
    Stopped,
    Error,
    Reconnecting,
}

#[derive(Debug, Clone, Serialize, Default)]
struct BridgeMetrics {
    messages_sent: u64,
    messages_received: u64,
    bytes_sent: u64,
    bytes_received: u64,
    errors: u64,
    reconnects: u64,
}

/// Active bridge handle
struct ActiveBridge {
    info: BridgeInfo,
    bridge: Box<dyn Bridge>,
    started_at: std::time::Instant,
    metrics: Arc<RwLock<BridgeMetrics>>,
    recent_errors: Arc<RwLock<Vec<String>>>,
}

/// Bridge service state
struct BridgeService {
    bridges: RwLock<HashMap<String, ActiveBridge>>,
    signal_tx: mpsc::Sender<Response>,
}

impl BridgeService {
    fn new(signal_tx: mpsc::Sender<Response>) -> Self {
        Self {
            bridges: RwLock::new(HashMap::new()),
            signal_tx,
        }
    }

    async fn create_bridge(
        &self,
        id: Option<String>,
        source: String,
        source_addr: String,
        target: String,
        target_addr: String,
        extra_config: Option<serde_json::Value>,
    ) -> Result<BridgeInfo> {
        let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());

        let spec = clasp_bridge::BridgeSpec {
            id: id.clone(),
            protocol: source.clone(),
            addr: source_addr.clone(),
            target: target.clone(),
            target_addr: target_addr.clone(),
            options: extra_config.clone(),
        };
        // Industrial protocols (Modbus, OPC UA) come from clasp-industrial.
        #[cfg(feature = "industrial")]
        let bridge = if clasp_industrial::handles(&spec.protocol) {
            clasp_industrial::create_bridge(spec)?
        } else {
            clasp_bridge::create_bridge(spec)?
        };
        #[cfg(not(feature = "industrial"))]
        let bridge = clasp_bridge::create_bridge(spec)?;

        // Start the bridge
        let signal_tx = self.signal_tx.clone();
        let bridge_id = id.clone();
        let mut bridge = bridge;

        // Create metrics tracking
        let metrics = Arc::new(RwLock::new(BridgeMetrics::default()));
        let recent_errors = Arc::new(RwLock::new(Vec::new()));
        let metrics_clone = metrics.clone();
        let errors_clone = recent_errors.clone();
        let started_at = std::time::Instant::now();
        let start_timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        match bridge.start().await {
            Ok(mut event_rx) => {
                // Spawn task to handle bridge events
                tokio::spawn(async move {
                    while let Some(event) = event_rx.recv().await {
                        match event {
                            BridgeEvent::ToClasp(msg) => {
                                // One signal, or one per message of a bundle.
                                let signals = signals::responses(&bridge_id, &msg);
                                metrics_clone.write().await.messages_received +=
                                    signals.len() as u64;
                                for signal in signals {
                                    let _ = signal_tx.send(signal).await;
                                }
                            }
                            BridgeEvent::Connected => {
                                let _ = signal_tx
                                    .send(Response::BridgeEvent {
                                        bridge_id: bridge_id.clone(),
                                        event: "connected".to_string(),
                                        data: None,
                                    })
                                    .await;
                            }
                            BridgeEvent::Disconnected { reason } => {
                                // Track reconnects
                                {
                                    let mut m = metrics_clone.write().await;
                                    m.reconnects += 1;
                                }
                                let _ = signal_tx
                                    .send(Response::BridgeEvent {
                                        bridge_id: bridge_id.clone(),
                                        event: "disconnected".to_string(),
                                        data: reason,
                                    })
                                    .await;
                            }
                            BridgeEvent::Error(e) => {
                                // Track errors
                                {
                                    let mut m = metrics_clone.write().await;
                                    m.errors += 1;
                                }
                                {
                                    let mut errs = errors_clone.write().await;
                                    errs.push(e.clone());
                                    // Keep only last 10 errors
                                    if errs.len() > 10 {
                                        errs.remove(0);
                                    }
                                }
                                let _ = signal_tx
                                    .send(Response::BridgeEvent {
                                        bridge_id: bridge_id.clone(),
                                        event: "error".to_string(),
                                        data: Some(e),
                                    })
                                    .await;
                            }
                        }
                    }
                });
            }
            Err(e) => {
                return Err(anyhow!("Failed to start bridge: {}", e));
            }
        }

        let info = BridgeInfo {
            id: id.clone(),
            source,
            source_addr,
            target,
            target_addr,
            active: true,
            started_at: Some(start_timestamp),
            uptime_secs: None, // Computed dynamically
            last_error: None,
            messages_sent: 0,
            messages_received: 0,
        };

        let active_bridge = ActiveBridge {
            info: info.clone(),
            bridge,
            started_at,
            metrics,
            recent_errors,
        };

        self.bridges.write().await.insert(id, active_bridge);

        Ok(info)
    }

    async fn delete_bridge(&self, id: &str) -> Result<()> {
        let mut bridges = self.bridges.write().await;
        if let Some(mut bridge) = bridges.remove(id) {
            bridge.bridge.stop().await?;
            release::udp_port(&bridge.info.source, &bridge.info.source_addr).await;
            Ok(())
        } else {
            Err(anyhow!("Bridge not found: {}", id))
        }
    }

    async fn list_bridges(&self) -> Vec<BridgeInfo> {
        let bridges = self.bridges.read().await;
        let mut result = Vec::new();

        for b in bridges.values() {
            let metrics = b.metrics.read().await;
            let errors = b.recent_errors.read().await;
            let uptime = b.started_at.elapsed().as_secs();

            result.push(BridgeInfo {
                id: b.info.id.clone(),
                source: b.info.source.clone(),
                source_addr: b.info.source_addr.clone(),
                target: b.info.target.clone(),
                target_addr: b.info.target_addr.clone(),
                active: b.bridge.is_running(),
                started_at: b.info.started_at,
                uptime_secs: Some(uptime),
                last_error: errors.last().cloned(),
                messages_sent: metrics.messages_sent,
                messages_received: metrics.messages_received,
            });
        }

        result
    }

    async fn get_diagnostics(&self, bridge_id: Option<String>) -> Result<serde_json::Value> {
        let bridges = self.bridges.read().await;

        if let Some(id) = bridge_id {
            // Get diagnostics for specific bridge
            if let Some(b) = bridges.get(&id) {
                let metrics = b.metrics.read().await.clone();
                let errors = b.recent_errors.read().await.clone();
                let _uptime = b.started_at.elapsed().as_secs();

                let status = if b.bridge.is_running() {
                    BridgeStatus::Running
                } else if !errors.is_empty() {
                    BridgeStatus::Error
                } else {
                    BridgeStatus::Stopped
                };

                let diag = BridgeDiagnostics {
                    id: b.info.id.clone(),
                    protocol: b.info.source.clone(),
                    status,
                    config: serde_json::json!({
                        "source_addr": b.info.source_addr,
                        "target": b.info.target,
                        "target_addr": b.info.target_addr,
                    }),
                    metrics,
                    last_activity: Some(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    ),
                    recent_errors: errors,
                };

                Ok(serde_json::to_value(diag).unwrap_or(serde_json::json!(null)))
            } else {
                Err(anyhow!("Bridge not found: {}", id))
            }
        } else {
            // Get summary diagnostics for all bridges
            let mut all_diags = Vec::new();

            for b in bridges.values() {
                let metrics = b.metrics.read().await.clone();
                let errors = b.recent_errors.read().await.clone();

                let status = if b.bridge.is_running() {
                    BridgeStatus::Running
                } else if !errors.is_empty() {
                    BridgeStatus::Error
                } else {
                    BridgeStatus::Stopped
                };

                all_diags.push(BridgeDiagnostics {
                    id: b.info.id.clone(),
                    protocol: b.info.source.clone(),
                    status,
                    config: serde_json::json!({
                        "source_addr": b.info.source_addr,
                        "target": b.info.target,
                        "target_addr": b.info.target_addr,
                    }),
                    metrics,
                    last_activity: None,
                    recent_errors: errors,
                });
            }

            Ok(serde_json::to_value(all_diags).unwrap_or(serde_json::json!([])))
        }
    }

    async fn health_check(&self) -> serde_json::Value {
        let bridges = self.bridges.read().await;
        let total = bridges.len();
        let running = bridges.values().filter(|b| b.bridge.is_running()).count();
        let errors: u64 = {
            let mut sum = 0u64;
            for b in bridges.values() {
                sum += b.metrics.read().await.errors;
            }
            sum
        };

        serde_json::json!({
            "status": if running == total && total > 0 { "healthy" } else if running > 0 { "degraded" } else { "idle" },
            "bridges_total": total,
            "bridges_running": running,
            "bridges_stopped": total - running,
            "total_errors": errors,
            "uptime_secs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        })
    }

    async fn send_signal(
        &self,
        bridge_id: &str,
        address: String,
        value: serde_json::Value,
        held: bool,
    ) -> Result<()> {
        let bridges = self.bridges.read().await;
        if let Some(bridge) = bridges.get(bridge_id) {
            let msg = signals::to_bridge(address, json_to_value(&value), held);
            let sent = bridge.bridge.send(msg).await;
            let mut metrics = bridge.metrics.write().await;
            match &sent {
                Ok(()) => metrics.messages_sent += 1,
                Err(_) => metrics.errors += 1,
            }
            Ok(sent?)
        } else {
            Err(anyhow!("Bridge not found: {}", bridge_id))
        }
    }
}

/// Convert CLASP Value to JSON
fn value_to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Null => serde_json::json!(null),
        Value::Bool(b) => serde_json::json!(b),
        Value::Int(i) => serde_json::json!(i),
        Value::Float(f) => serde_json::json!(f),
        Value::String(s) => serde_json::json!(s),
        Value::Bytes(b) => serde_json::json!(base64_encode(b)),
        Value::Array(arr) => {
            serde_json::json!(arr.iter().map(value_to_json).collect::<Vec<_>>())
        }
        Value::Map(map) => {
            let obj: serde_json::Map<String, serde_json::Value> = map
                .iter()
                .map(|(k, v)| (k.clone(), value_to_json(v)))
                .collect();
            serde_json::Value::Object(obj)
        }
    }
}

/// Convert JSON to CLASP Value
fn json_to_value(value: &serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::Null
            }
        }
        serde_json::Value::String(s) => Value::String(s.clone()),
        serde_json::Value::Array(arr) => Value::Array(arr.iter().map(json_to_value).collect()),
        serde_json::Value::Object(obj) => {
            let map: HashMap<String, Value> = obj
                .iter()
                .map(|(k, v)| (k.clone(), json_to_value(v)))
                .collect();
            Value::Map(map)
        }
    }
}

/// Simple base64 encoding
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;

        result.push(ALPHABET[b0 >> 2] as char);
        result.push(ALPHABET[((b0 & 0x03) << 4) | (b1 >> 4)] as char);

        if chunk.len() > 1 {
            result.push(ALPHABET[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            result.push('=');
        }

        if chunk.len() > 2 {
            result.push(ALPHABET[b2 & 0x3f] as char);
        } else {
            result.push('=');
        }
    }
    result
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize logging to stderr
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::INFO.into()),
        )
        .init();

    info!("CLASP Bridge Service starting...");

    // Channel for sending async responses
    let (tx, mut rx) = mpsc::channel::<Response>(100);
    let service = Arc::new(BridgeService::new(tx));

    let lines = output::Lines::stdout();

    // Spawn stdout writer for async events
    let events = lines.clone();
    let stdout_handle = tokio::spawn(async move {
        while let Some(response) = rx.recv().await {
            events.write(&response).await;
        }
    });

    // Send ready signal
    lines
        .write(&Response::Ready {
            protocols: {
                #[allow(unused_mut)]
                let mut names = clasp_bridge::factory::protocols();
                #[cfg(feature = "industrial")]
                names.extend(clasp_industrial::protocols());
                names
            },
        })
        .await;

    info!("Bridge service ready");

    // Read commands from stdin
    let stdin = tokio::io::stdin();
    let mut reader = BufReader::new(stdin);
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => {
                // EOF - parent process closed stdin
                info!("EOF received, shutting down");
                break;
            }
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                debug!("Received: {}", trimmed);

                let (response, is_shutdown) = match serde_json::from_str::<Request>(trimmed) {
                    Ok(Request::Browse {
                        request_id,
                        protocol,
                        addr,
                        options,
                        at,
                    }) => {
                        let ask = browse::Ask {
                            request_id,
                            protocol,
                            addr,
                            options,
                            at,
                        };
                        let events = lines.clone();
                        tokio::spawn(async move { events.write(&browse::answer(ask).await).await });
                        continue;
                    }
                    Ok(request) => {
                        let is_shutdown = matches!(request, Request::Shutdown);
                        (handle_request(&service, request).await, is_shutdown)
                    }
                    Err(e) => (Response::error(format!("Invalid JSON: {}", e), None), false),
                };
                lines.write(&response).await;
                if is_shutdown {
                    break;
                }
            }
            Err(e) => {
                error!("Error reading stdin: {}", e);
                break;
            }
        }
    }

    // Cleanup
    stdout_handle.abort();
    info!("Bridge service stopped");

    Ok(())
}

async fn handle_request(service: &Arc<BridgeService>, request: Request) -> Response {
    match request {
        Request::CreateBridge {
            id,
            source,
            source_addr,
            target,
            target_addr,
            config,
        } => match service
            .create_bridge(id.clone(), source, source_addr, target, target_addr, config)
            .await
        {
            Ok(info) => Response::ok(serde_json::to_value(info).unwrap_or(serde_json::json!(null))),
            Err(e) => Response::error(e.to_string(), id),
        },
        Request::DeleteBridge { id } => match service.delete_bridge(&id).await {
            Ok(()) => Response::ok(serde_json::json!({"deleted": id})),
            Err(e) => Response::error(e.to_string(), None),
        },
        Request::ListBridges => {
            let bridges = service.list_bridges().await;
            Response::ok(serde_json::to_value(bridges).unwrap_or(serde_json::json!([])))
        }
        Request::GetDiagnostics { bridge_id } => match service.get_diagnostics(bridge_id).await {
            Ok(data) => Response::ok(data),
            Err(e) => Response::error(e.to_string(), None),
        },
        Request::HealthCheck => Response::ok(service.health_check().await),
        Request::SendSignal {
            bridge_id,
            address,
            value,
            held,
            request_id,
        } => match service.send_signal(&bridge_id, address, value, held).await {
            Ok(()) => Response::Ok {
                data: serde_json::json!({"sent": true}),
                request_id,
            },
            Err(e) => Response::Error {
                message: e.to_string(),
                bridge_id: None,
                request_id,
            },
        },
        Request::ListMidiPorts { request_id } => Response::Ok {
            // midir asks the system, which can take a moment: off the runtime.
            data: tokio::task::spawn_blocking(midi_ports::list)
                .await
                .unwrap_or_else(|_| serde_json::json!({ "inputs": [], "outputs": [] })),
            request_id,
        },
        Request::SclPoints {
            request_id,
            scl,
            ied,
            protocol,
        } => match scl_points::points(protocol.as_deref(), &scl, ied.as_deref()) {
            Ok(data) => Response::Ok { data, request_id },
            Err(message) => Response::Error {
                message,
                bridge_id: None,
                request_id,
            },
        },
        Request::Browse { .. } => unreachable!("browse is answered on its own"),
        Request::Ping => Response::ok(serde_json::json!({"pong": true})),
        Request::Shutdown => Response::ok(serde_json::json!({"shutdown": true})),
    }
}

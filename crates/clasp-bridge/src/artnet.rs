//! Art-Net bridge

use artnet_protocol::{ArtCommand, Output, Poll};
use async_trait::async_trait;
use clasp_core::{Message, SetMessage, Value};
use parking_lot::Mutex;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{debug, error, info};

use crate::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};

/// Art-Net port
const ARTNET_PORT: u16 = 6454;

/// Art-Net bridge configuration
#[derive(Debug, Clone)]
pub struct ArtNetBridgeConfig {
    /// Local address to bind
    pub bind_addr: String,
    /// Remote Art-Net node (for output)
    pub remote_addr: Option<String>,
    /// Universes to listen to (empty = all)
    pub universes: Vec<u16>,
    /// Address namespace
    pub namespace: String,
}

impl Default for ArtNetBridgeConfig {
    fn default() -> Self {
        Self {
            bind_addr: format!("0.0.0.0:{}", ARTNET_PORT),
            remote_addr: None,
            universes: vec![],
            namespace: "/artnet".to_string(),
        }
    }
}

/// Art-Net to Clasp bridge
pub struct ArtNetBridge {
    config: BridgeConfig,
    artnet_config: ArtNetBridgeConfig,
    socket: Option<Arc<UdpSocket>>,
    running: Arc<Mutex<bool>>,
    /// The receive task, which holds the socket; `stop` ends it so the
    /// port is free again when `stop` returns.
    receiving: Option<tokio::task::JoinHandle<()>>,
    /// Current DMX values per universe (for delta detection)
    dmx_state: Arc<Mutex<std::collections::HashMap<u16, [u8; 512]>>>,
}

impl ArtNetBridge {
    pub fn new(artnet_config: ArtNetBridgeConfig) -> Self {
        let config = BridgeConfig {
            name: "Art-Net Bridge".to_string(),
            protocol: "artnet".to_string(),
            bidirectional: true,
            ..Default::default()
        };

        Self {
            config,
            artnet_config,
            socket: None,
            running: Arc::new(Mutex::new(false)),
            receiving: None,
            dmx_state: Arc::new(Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// Send Art-Net poll to discover nodes
    pub async fn poll(&self) -> Result<()> {
        let socket = self
            .socket
            .as_ref()
            .ok_or_else(|| BridgeError::ConnectionFailed("Not connected".to_string()))?;

        let poll = ArtCommand::Poll(Poll::default());
        let bytes = poll
            .into_buffer()
            .map_err(|e| BridgeError::Protocol(format!("Failed to encode poll: {:?}", e)))?;

        // Broadcast poll
        let broadcast = SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), ARTNET_PORT);
        socket
            .send_to(&bytes, broadcast)
            .await
            .map_err(|e| BridgeError::Send(e.to_string()))?;

        debug!("Sent Art-Net poll");
        Ok(())
    }

    /// Send DMX data to a universe
    pub async fn send_dmx(&self, universe: u16, data: &[u8]) -> Result<()> {
        let socket = self
            .socket
            .as_ref()
            .ok_or_else(|| BridgeError::ConnectionFailed("Not connected".to_string()))?;

        let remote = self
            .artnet_config
            .remote_addr
            .as_ref()
            .ok_or_else(|| BridgeError::Send("No remote address configured".to_string()))?;

        let remote_addr: SocketAddr = remote
            .parse()
            .map_err(|e| BridgeError::Send(format!("Invalid remote address: {}", e)))?;

        // Create DMX output command
        // In artnet_protocol 0.2, Output has: version, sequence, physical, subnet, length, data
        // The subnet field is used for the universe/subnet addressing
        let output = Output {
            subnet: universe,
            data: data.to_vec(),
            length: data.len() as u16,
            ..Default::default()
        };

        let command = ArtCommand::Output(output);
        let bytes = command
            .into_buffer()
            .map_err(|e| BridgeError::Protocol(format!("Failed to encode DMX: {:?}", e)))?;

        socket
            .send_to(&bytes, remote_addr)
            .await
            .map_err(|e| BridgeError::Send(e.to_string()))?;

        debug!("Sent DMX to universe {} ({} bytes)", universe, data.len());
        Ok(())
    }
}

/// A bridge dropped without `stop` still gives its port back.
impl Drop for ArtNetBridge {
    fn drop(&mut self) {
        if let Some(task) = self.receiving.take() {
            task.abort();
        }
    }
}

#[async_trait]
impl Bridge for ArtNetBridge {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if *self.running.lock() {
            return Err(BridgeError::Other("Bridge already running".to_string()));
        }

        let socket = UdpSocket::bind(&self.artnet_config.bind_addr)
            .await
            .map_err(|e| BridgeError::ConnectionFailed(e.to_string()))?;

        // Enable broadcast for poll
        socket
            .set_broadcast(true)
            .map_err(|e| BridgeError::ConnectionFailed(e.to_string()))?;

        info!(
            "Art-Net bridge listening on {}",
            self.artnet_config.bind_addr
        );

        let socket = Arc::new(socket);
        self.socket = Some(socket.clone());
        *self.running.lock() = true;

        let (tx, rx) = mpsc::channel(100);
        let running = self.running.clone();
        let namespace = self.artnet_config.namespace.clone();
        let universes = self.artnet_config.universes.clone();
        let dmx_state = self.dmx_state.clone();

        // Spawn receiver task
        self.receiving = Some(tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];

            let _ = tx.send(BridgeEvent::Connected).await;

            while *running.lock() {
                match socket.recv_from(&mut buf).await {
                    Ok((len, from)) => {
                        // Parse Art-Net packet
                        match ArtCommand::from_buffer(&buf[..len]) {
                            Ok(command) => {
                                if let Some(messages) =
                                    artnet_to_clasp(&command, &namespace, &universes, &dmx_state)
                                {
                                    for msg in messages {
                                        if tx
                                            .send(BridgeEvent::ToClasp(Box::new(msg)))
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                debug!("Art-Net decode error from {}: {:?}", from, e);
                            }
                        }
                    }
                    Err(e) => {
                        error!("Art-Net receive error: {}", e);
                    }
                }
            }

            let _ = tx.send(BridgeEvent::Disconnected { reason: None }).await;
        }));

        Ok(rx)
    }

    async fn stop(&mut self) -> Result<()> {
        *self.running.lock() = false;
        // The task waits in a receive and would see the flag only when a
        // packet came; ending it drops its handle on the socket.
        if let Some(task) = self.receiving.take() {
            task.abort();
            let _ = task.await;
        }
        self.socket = None;
        info!("Art-Net bridge stopped");
        Ok(())
    }

    async fn send(&self, message: Message) -> Result<()> {
        if let Message::Set(set) = &message {
            // Parse address: {namespace}/{universe}/{channel}
            let parts: Vec<&str> = set
                .address
                .strip_prefix(self.artnet_config.namespace.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
                .map(|rest| rest.split('/').collect())
                .unwrap_or_default();

            if parts.len() >= 2 {
                let universe: u16 = parts[0]
                    .parse()
                    .map_err(|_| BridgeError::Mapping("Invalid universe".to_string()))?;
                let channel: usize = parts[1]
                    .parse()
                    .map_err(|_| BridgeError::Mapping("Invalid channel".to_string()))?;

                if channel > 0 && channel <= 512 {
                    // Every number is a level 0 to 255, as for DMX.
                    let value = crate::mapping::dmx_level(&set.value);

                    // Get the DMX data, update it, then release the lock before await
                    let dmx_copy = {
                        let mut state = self.dmx_state.lock();
                        let dmx = state.entry(universe).or_insert([0u8; 512]);
                        dmx[channel - 1] = value;
                        *dmx // Copy the array
                    };

                    // Now send without holding the lock
                    self.send_dmx(universe, &dmx_copy).await?;
                }
            }
        }

        Ok(())
    }

    fn is_running(&self) -> bool {
        *self.running.lock()
    }

    fn namespace(&self) -> &str {
        &self.artnet_config.namespace
    }
}

/// Convert Art-Net command to Clasp messages
fn artnet_to_clasp(
    command: &ArtCommand,
    namespace: &str,
    filter_universes: &[u16],
    dmx_state: &Arc<Mutex<std::collections::HashMap<u16, [u8; 512]>>>,
) -> Option<Vec<Message>> {
    match command {
        ArtCommand::Output(output) => {
            // In artnet_protocol 0.2, use subnet field for universe
            let universe = output.subnet;

            // Check universe filter
            if !filter_universes.is_empty() && !filter_universes.contains(&universe) {
                return None;
            }

            let data: &[u8] = &output.data;

            // Compare with previous state to only send changes
            let mut state = dmx_state.lock();
            let prev = state.entry(universe).or_insert([0u8; 512]);

            let mut messages = Vec::new();

            for (i, &value) in data.iter().enumerate() {
                if value != prev[i] {
                    prev[i] = value;

                    messages.push(Message::Set(SetMessage {
                        address: format!("{}/{}/{}", namespace, universe, i + 1),
                        value: Value::Int(value as i64),
                        revision: None,
                        lock: false,
                        unlock: false,
                        ttl: None,
                    }));
                }
            }

            if messages.is_empty() {
                None
            } else {
                Some(messages)
            }
        }
        ArtCommand::Poll(_) => {
            debug!("Received Art-Net Poll");
            None
        }
        ArtCommand::PollReply(reply) => {
            debug!("Received Art-Net PollReply from {:?}", reply.address);
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_default() {
        let config = ArtNetBridgeConfig::default();
        assert_eq!(config.namespace, "/artnet");
        assert!(config.universes.is_empty());
    }

    fn set(address: &str, value: Value) -> Message {
        Message::Set(SetMessage {
            address: address.into(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    /// The DMX data of the next ArtDmx packet the node gets.
    async fn next_frame(node: &UdpSocket) -> Vec<u8> {
        let mut buf = vec![0u8; 1024];
        let (len, _) =
            tokio::time::timeout(std::time::Duration::from_secs(2), node.recv_from(&mut buf))
                .await
                .expect("an ArtDmx packet")
                .unwrap();
        match ArtCommand::from_buffer(&buf[..len]).unwrap() {
            ArtCommand::Output(output) => output.data.to_vec(),
            other => panic!("expected ArtDmx, got {:?}", other),
        }
    }

    /// Every number is a level (a float rounds to the nearest one) and a
    /// value that is not a number sets 0, as in 4.5.0, checked on the ArtDmx
    /// packets the bridge sends.
    #[tokio::test]
    async fn values_become_levels_on_the_wire() {
        let node = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut bridge = ArtNetBridge::new(ArtNetBridgeConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            remote_addr: Some(node.local_addr().unwrap().to_string()),
            ..Default::default()
        });
        let _events = bridge.start().await.unwrap();
        bridge
            .send(set("/artnet/0/1", Value::Float(127.6)))
            .await
            .unwrap();
        assert_eq!(next_frame(&node).await[0], 128);
        bridge
            .send(set("/artnet/0/2", Value::Float(200.0)))
            .await
            .unwrap();
        assert_eq!(next_frame(&node).await[1], 200, "200.0 is level 200");
        bridge
            .send(set("/artnet/0/1", Value::String("x".into())))
            .await
            .unwrap();
        let data = next_frame(&node).await;
        assert_eq!((data[0], data[1]), (0, 200), "a string sets 0");
        bridge.stop().await.unwrap();
    }

    /// Output reads the universe and channel after the namespace, whatever
    /// its depth.
    #[tokio::test]
    async fn output_works_under_a_namespace_of_several_segments() {
        let node = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut bridge = ArtNetBridge::new(ArtNetBridgeConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            remote_addr: Some(node.local_addr().unwrap().to_string()),
            namespace: "/stage/artnet".to_string(),
            ..Default::default()
        });
        let _events = bridge.start().await.unwrap();
        bridge
            .send(set("/stage/artnet/0/3", Value::Int(42)))
            .await
            .unwrap();
        assert_eq!(next_frame(&node).await[2], 42);
        bridge.stop().await.unwrap();
    }
}

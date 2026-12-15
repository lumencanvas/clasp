//! A TCP forwarder that can be cut and restored, to drop a client's
//! connection without stopping the router.

use parking_lot::Mutex;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::find_available_port;

/// A TCP forwarder in front of the router that can be cut and restored on
/// the same port, so a client loses its connection without the router
/// going away.
pub struct Proxy {
    port: u16,
    target: u16,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Proxy {
    /// Forward a new port to `target` on 127.0.0.1.
    pub async fn start(target: u16) -> Self {
        let proxy = Self {
            port: find_available_port().await,
            target,
            tasks: Arc::new(Mutex::new(Vec::new())),
        };
        proxy.restore().await;
        proxy
    }

    /// The WebSocket URL of the forwarded port.
    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.port)
    }

    /// Close the listener and every forwarded connection.
    pub fn cut(&self) {
        for task in self.tasks.lock().drain(..) {
            task.abort();
        }
    }

    /// Listen again on the same port.
    pub async fn restore(&self) {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.unwrap();
        let target = self.target;
        let tasks = Arc::clone(&self.tasks);
        let accept = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                let forward = tokio::spawn(async move {
                    if let Ok(mut outbound) = TcpStream::connect(("127.0.0.1", target)).await {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
                tasks.lock().push(forward);
            }
        });
        self.tasks.lock().push(accept);
    }
}

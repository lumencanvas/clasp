//! Serving the router: on any transport server, on WebSocket and QUIC, and
//! on several transports and the MQTT and OSC adapters at once.

use super::*;

impl Router {
    /// Check the event log before serving, and note where a shared log's
    /// stream is so this pod's consumer starts there.
    ///
    /// The in-memory event log numbers events per router, so its cursors mean
    /// nothing on another pod. It is refused in a cluster.
    pub(super) async fn prepare_event_log(&self) -> Result<()> {
        let Some(log) = self.event_log.as_ref() else {
            return Ok(());
        };
        if !log.is_shared() && self.bus_interest.is_active() {
            return Err(RouterError::Config(
                "the in-memory event log serves a single router; it cannot be used with a cross-pod signal bus"
                    .to_string(),
            ));
        }
        #[cfg(feature = "nats")]
        if let Some(shared) = log.as_shared() {
            shared
                .open()
                .await
                .map_err(|e| RouterError::Config(format!("event log: {e}")))?;
        }
        Ok(())
    }

    /// Serve using any TransportServer implementation.
    ///
    /// This is the core method that all transport-specific methods use internally.
    /// Use this when you have a custom transport or want full control.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use clasp_router::Router;
    /// use clasp_transport::WebSocketServer;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let router = Router::default();
    /// let server = WebSocketServer::bind("0.0.0.0:7330").await?;
    /// router.serve_on(server).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_on<S>(&self, mut server: S) -> Result<()>
    where
        S: TransportServer + 'static,
        S::Sender: 'static,
        S::Receiver: 'static,
    {
        self.prepare_event_log().await?;
        // The mailbox has to exist before the first session is registered in
        // the presence store, or a peer could look a session up and publish
        // to a subject nobody receives yet. A no-op unless both a cross-pod
        // bus and a presence store are configured.
        self.presence.ensure_mailbox(&self.bus_interest).await;
        // Likewise the late-joiner state subjects, before the first client
        // subscription can send a request. A no-op without a cross-pod bus.
        self.bus_interest.ensure_state_sync(&self.pod_id).await;

        info!("Router accepting connections");
        *self.running.write() = true;

        // Subscribe before starting the background tasks. Each task takes its
        // own subscription as it is started, so a `stop()` that lands right
        // after and ends those tasks is seen by this accept loop too. With
        // the order reversed, the loop could miss that signal and keep
        // accepting connections with no background tasks behind it.
        let mut shutdown_rx = self.shutdown.subscribe();
        self.ensure_background_tasks();

        while *self.running.read() {
            let (sender, receiver, addr) = tokio::select! {
                _ = shutdown_rx.changed() => {
                    info!("Router shutting down, no longer accepting connections");
                    break;
                }
                accepted = server.accept() => match accepted {
                    Ok(conn) => conn,
                    Err(e) => {
                        warn!("Accept error: {}", e);
                        continue;
                    }
                },
            };

            // Enforce max_sessions; dropping sender and receiver closes it.
            let Some(slot) = self.connection_slot(addr) else {
                continue;
            };

            debug!("New connection from {}", addr);
            #[cfg(feature = "metrics")]
            metrics::gauge!("clasp_sessions_active").increment(1.0);
            let transport = crate::session::Peer::transport_of::<S>();
            self.handle_connection(Arc::new(sender), receiver, addr, transport, slot);
        }

        Ok(())
    }

    /// Start the router on WebSocket (default, recommended).
    ///
    /// WebSocket is the universal baseline transport:
    /// - Works in browsers
    /// - Works on all hosting platforms (including DO App Platform)
    /// - Easy firewall/proxy traversal
    ///
    /// Default port: 7330
    #[cfg(feature = "websocket")]
    pub async fn serve_websocket(&self, addr: &str) -> Result<()> {
        self.serve_websocket_with(addr, clasp_transport::WebSocketConfig::default())
            .await
    }

    /// Start the router on WebSocket with `config` (queue bounds, timeouts,
    /// frame limits).
    #[cfg(feature = "websocket")]
    pub async fn serve_websocket_with(
        &self,
        addr: &str,
        config: clasp_transport::WebSocketConfig,
    ) -> Result<()> {
        let server = WebSocketServer::bind(addr).await?.with_config(config);
        info!("WebSocket server listening on {}", addr);
        self.serve_on(server).await
    }

    /// Start the router on WebSocket over TLS (`wss://`), with `tls` built by
    /// the caller (`clasp_transport::rustls`). A plain HTTP request to the
    /// port is still answered with 200 for load balancer probes.
    #[cfg(feature = "websocket-tls")]
    pub async fn serve_websocket_tls(
        &self,
        addr: &str,
        tls: std::sync::Arc<clasp_transport::rustls::ServerConfig>,
    ) -> Result<()> {
        self.serve_websocket_tls_with(addr, tls, clasp_transport::WebSocketConfig::default())
            .await
    }

    /// [`Self::serve_websocket_tls`] with WebSocket settings.
    #[cfg(feature = "websocket-tls")]
    pub async fn serve_websocket_tls_with(
        &self,
        addr: &str,
        tls: std::sync::Arc<clasp_transport::rustls::ServerConfig>,
        config: clasp_transport::WebSocketConfig,
    ) -> Result<()> {
        let server = WebSocketServer::bind(addr)
            .await?
            .with_config(config)
            .with_tls(tls);
        info!("WebSocket server listening on {} (TLS)", addr);
        self.serve_on(server).await
    }

    /// Backward-compatible alias for `serve_websocket`.
    #[cfg(feature = "websocket")]
    pub async fn serve(&self, addr: &str) -> Result<()> {
        self.serve_websocket(addr).await
    }

    /// Start the router on QUIC.
    ///
    /// QUIC is ideal for native applications:
    /// - 0-RTT connection establishment
    /// - Connection migration (mobile networks)
    /// - Built-in encryption (TLS 1.3)
    /// - Lower latency than WebSocket
    ///
    /// **WARNING**: QUIC requires UDP, which is NOT supported on:
    /// - DigitalOcean App Platform
    /// - Many PaaS providers
    /// - Some corporate firewalls
    ///
    /// Use a VPS/Droplet for QUIC support.
    ///
    /// Default port: 7331 (to avoid conflict with WebSocket on 7330)
    #[cfg(feature = "quic")]
    pub async fn serve_quic(
        &self,
        addr: SocketAddr,
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
    ) -> Result<()> {
        let server =
            QuicTransport::new_server(addr, cert_der, key_der).map_err(RouterError::Transport)?;
        info!("QUIC server listening on {}", addr);
        self.serve_quic_transport(server).await
    }

    /// Serve on multiple transports simultaneously.
    ///
    /// All transports share the same router state, so a client connected via
    /// WebSocket can communicate with a client connected via QUIC.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use clasp_router::{Router, TransportConfig};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let router = Router::default();
    /// router.serve_multi(vec![
    ///     TransportConfig::WebSocket { addr: "0.0.0.0:7330".into() },
    ///     // QUIC requires feature and UDP support
    ///     // TransportConfig::Quic { addr: "0.0.0.0:7331".parse()?, cert, key },
    /// ]).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_multi(&self, transports: Vec<TransportConfig>) -> Result<()> {
        use futures::future::try_join_all;

        if transports.is_empty() {
            return Err(RouterError::Config("No transports configured".into()));
        }

        let mut handles = vec![];

        for config in transports {
            // Unused only in a build with no transport feature.
            #[allow(unused_variables)]
            let router = self.clone_internal();
            let handle = tokio::spawn(async move {
                match config {
                    #[cfg(feature = "websocket")]
                    TransportConfig::WebSocket { addr } => router.serve_websocket(&addr).await,
                    #[cfg(feature = "quic")]
                    TransportConfig::Quic { addr, cert, key } => {
                        router.serve_quic(addr, cert, key).await
                    }
                    #[allow(unreachable_patterns)]
                    _ => Err(RouterError::Config(
                        "Transport not enabled at compile time".into(),
                    )),
                }
            });
            handles.push(handle);
        }

        // Wait for all transports (or first error)
        let results = try_join_all(handles)
            .await
            .map_err(|e| RouterError::Config(format!("Transport task failed: {}", e)))?;

        // Check for errors from any transport
        for result in results {
            result?;
        }

        Ok(())
    }

    /// Serve all configured protocols simultaneously.
    ///
    /// This is the recommended way to run a multi-protocol CLASP server.
    /// All protocols share the same router state, so clients connected via
    /// different protocols can communicate seamlessly.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use clasp_router::{Router, MultiProtocolConfig};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let router = Router::default();
    /// let config = MultiProtocolConfig {
    ///     websocket_addr: Some("0.0.0.0:7330".into()),
    ///     ..Default::default()
    /// };
    /// router.serve_all(config).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_all(
        &self,
        // Unused only in a build with no transport feature.
        #[allow(unused_variables)] config: MultiProtocolConfig,
    ) -> Result<()> {
        use futures::future::select_all;

        // The event log check, and a shared log's starting point, before the
        // background tasks start its consumer below; the WebSocket serve
        // spawned here does it too late, and the adapters not at all.
        self.prepare_event_log().await?;
        // The pod's own bus subjects, before an MQTT or OSC client can need
        // them. `serve_on` does the same for WebSocket; this covers a pod that
        // serves only the adapters. Both calls do nothing the second time.
        self.presence.ensure_mailbox(&self.bus_interest).await;
        self.bus_interest.ensure_state_sync(&self.pod_id).await;

        let mut handles: Vec<tokio::task::JoinHandle<Result<()>>> = vec![];
        #[allow(unused_mut)]
        let mut protocol_names: Vec<&str> = vec![];

        // WebSocket server
        #[cfg(feature = "websocket")]
        if let Some(ref addr) = config.websocket_addr {
            info!("Starting WebSocket server on {}", addr);
            protocol_names.push("WebSocket");
            let router = self.clone_internal();
            let addr = addr.clone();
            let ws = config.websocket_config.clone().unwrap_or_default();
            #[cfg(feature = "websocket-tls")]
            if let Some(tls) = config.websocket_tls.clone() {
                handles.push(tokio::spawn(async move {
                    router.serve_websocket_tls_with(&addr, tls, ws).await
                }));
            } else {
                handles.push(tokio::spawn(async move {
                    router.serve_websocket_with(&addr, ws).await
                }));
            }
            #[cfg(not(feature = "websocket-tls"))]
            handles.push(tokio::spawn(async move {
                router.serve_websocket_with(&addr, ws).await
            }));
        }

        // QUIC server
        #[cfg(feature = "quic")]
        if let Some(ref quic_config) = config.quic {
            info!("Starting QUIC server on {}", quic_config.addr);
            protocol_names.push("QUIC");
            let router = self.clone_internal();
            let addr = quic_config.addr;
            let cert = quic_config.cert.clone();
            let key = quic_config.key.clone();
            handles.push(tokio::spawn(async move {
                router.serve_quic(addr, cert, key).await
            }));
        }

        // MQTT server adapter
        #[cfg(feature = "mqtt-server")]
        if let Some(mut mqtt_config) = config.mqtt {
            info!("Starting MQTT server on {}", mqtt_config.bind_addr);
            protocol_names.push("MQTT");
            // An authenticated router must not have an anonymous side door:
            // MQTT clients present a token as the password and are held to
            // its scopes, like any other client.
            if self.config.security_mode == SecurityMode::Authenticated {
                mqtt_config.require_auth = true;
            }
            let mut adapter = crate::adapters::MqttServerAdapter::new(
                mqtt_config,
                Arc::clone(&self.sessions),
                Arc::clone(&self.subscriptions),
                Arc::clone(&self.state),
            );
            if let Some(ref validator) = self.token_validator {
                adapter = adapter.with_validator(Arc::clone(validator));
            }
            if let Some(ref write_validator) = self.write_validator {
                adapter = adapter.with_write_validator(Arc::clone(write_validator));
            }
            if let Some(ref transforms) = self.transforms {
                adapter = adapter.with_transforms(Arc::clone(transforms));
            }
            let adapter = adapter
                .with_bus(Arc::clone(&self.bus_interest))
                .with_deliverer(self.deliverer())
                .with_router_stop(self.shutdown.subscribe());
            handles.push(tokio::spawn(async move { adapter.serve().await }));
        }

        // OSC server adapter
        #[cfg(feature = "osc-server")]
        if let Some(osc_config) = config.osc {
            info!("Starting OSC server on {}", osc_config.bind_addr);
            if self.config.security_mode == SecurityMode::Authenticated {
                warn!(
                    "OSC has no authentication: anyone who can reach {} can read and write \
                     through it although the router requires tokens",
                    osc_config.bind_addr
                );
            }
            protocol_names.push("OSC");
            let mut adapter = crate::adapters::OscServerAdapter::new(
                osc_config,
                Arc::clone(&self.sessions),
                Arc::clone(&self.subscriptions),
                Arc::clone(&self.state),
            );
            if let Some(ref write_validator) = self.write_validator {
                adapter = adapter.with_write_validator(Arc::clone(write_validator));
            }
            if let Some(ref transforms) = self.transforms {
                adapter = adapter.with_transforms(Arc::clone(transforms));
            }
            let adapter = adapter
                .with_bus(Arc::clone(&self.bus_interest))
                .with_deliverer(self.deliverer())
                .with_router_stop(self.shutdown.subscribe());
            handles.push(tokio::spawn(async move { adapter.serve().await }));
        }

        if handles.is_empty() {
            return Err(RouterError::Config("No protocols configured".into()));
        }

        info!(
            "Multi-protocol server running with {} protocols: {}",
            handles.len(),
            protocol_names.join(", ")
        );

        *self.running.write() = true;

        self.ensure_background_tasks();

        // Wait for any server to complete (usually due to error or shutdown).
        // One that fails leaves the others running; the first failure is
        // returned once all have ended, so a process whose only listener
        // could not bind exits with an error rather than as if stopped.
        let mut first_error: Option<RouterError> = None;
        loop {
            if handles.is_empty() {
                break;
            }

            let (result, _index, remaining) = select_all(handles).await;
            handles = remaining;

            match result {
                Ok(Ok(())) => {
                    // Server completed normally (shutdown)
                    debug!("Protocol server completed normally");
                }
                Ok(Err(e)) => {
                    error!("Protocol server error: {}", e);
                    first_error.get_or_insert(e);
                }
                Err(e) => {
                    error!("Protocol server task panicked: {}", e);
                    first_error.get_or_insert(RouterError::Protocol(format!(
                        "protocol server task failed: {}",
                        e
                    )));
                }
            }
        }

        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Handle a new connection
    pub(super) fn handle_connection(
        &self,
        sender: Arc<dyn TransportSender>,
        receiver: impl TransportReceiver + 'static,
        addr: SocketAddr,
        transport: &'static str,
        slot: connection_slots::ConnectionSlot,
    ) {
        let outbox = crate::delivery::Outbox::new(sender);
        outbox.set_peer(crate::session::Peer {
            transport,
            addr: Some(addr),
        });
        let conn = connection::Connection {
            sessions: Arc::clone(&self.sessions),
            subscriptions: Arc::clone(&self.subscriptions),
            state: Arc::clone(&self.state),
            config: self.config.clone(),
            running: Arc::clone(&self.running),
            shutdown_rx: self.shutdown.subscribe(),
            token_validator: self.token_validator.clone(),
            security_mode: self.config.security_mode,
            p2p_capabilities: Arc::clone(&self.p2p_capabilities),
            gesture_registry: self.gesture_registry.clone(),
            write_validator: self.write_validator.clone(),
            deliverer: self.deliverer(),
            outbox,
            transforms: self.transforms.clone(),
            bus_interest: Arc::clone(&self.bus_interest),
            presence: Arc::clone(&self.presence),
            event_log: self.event_log.clone(),
        };
        let conn_span =
            tracing::info_span!("connection", session_id = tracing::field::Empty, remote = %addr);
        tokio::spawn(conn.run(receiver, addr, slot).instrument(conn_span));
    }
}

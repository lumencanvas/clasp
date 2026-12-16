//! Reconnecting after the connection drops: the backoff loop, the
//! handshake on a new connection, and resubscribing.

use super::*;

impl Clasp {
    /// Start the reconnect loop (call after initial connect)
    pub fn start_reconnect_loop(self: &Arc<Self>) {
        if !self.reconnect {
            return;
        }

        let client = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                // Wait for disconnect notification
                client.reconnect_notify.notified().await;

                if client.intentionally_closed.load(Ordering::SeqCst) {
                    break;
                }

                // Attempt reconnection with exponential backoff
                loop {
                    let attempts = client.reconnect_attempts.fetch_add(1, Ordering::SeqCst);

                    if client.max_reconnect_attempts > 0
                        && attempts >= client.max_reconnect_attempts
                    {
                        error!(
                            "Max reconnect attempts ({}) reached",
                            client.max_reconnect_attempts
                        );
                        break;
                    }

                    // Exponential backoff: base * 1.5^attempts, max 30 seconds
                    let base_ms = client.reconnect_interval_ms;
                    let delay_ms =
                        (base_ms as f64 * 1.5_f64.powi(attempts as i32)).min(30000.0) as u64;

                    info!("Reconnect attempt {} in {}ms", attempts + 1, delay_ms);
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;

                    if client.intentionally_closed.load(Ordering::SeqCst) {
                        break;
                    }

                    // Clone the Arc and get a mutable reference for reconnection
                    // We need to use unsafe or restructure - let's use a different approach
                    match client.try_reconnect().await {
                        Ok(()) => {
                            info!("Reconnected successfully");
                            client.reconnect_attempts.store(0, Ordering::SeqCst);

                            // Resubscribe to all patterns
                            if let Err(e) = client.resubscribe_all().await {
                                warn!("Failed to resubscribe: {}", e);
                            }
                            if let Err(e) = client.resend_gets().await {
                                warn!("Failed to ask again for waiting GETs: {}", e);
                            }
                            break;
                        }
                        Err(ClientError::TokenRefused { code, message }) => {
                            error!("Token refused ({}): {}; not reconnecting", code, message);
                            break;
                        }
                        Err(e) => {
                            warn!("Reconnect failed: {}", e);
                        }
                    }
                }
            }
        });
    }

    /// Internal reconnect attempt
    async fn try_reconnect(&self) -> Result<()> {
        info!("Attempting to reconnect to {}", self.url);

        // Connect WebSocket
        let (sender, mut receiver) = <WebSocketTransport as Transport>::connect(&self.url).await?;

        // Create send channel
        let (tx, mut rx) = mpsc::channel::<Bytes>(100);
        *self.sender.write() = Some(tx);

        // Spawn sender task
        let sender = Arc::new(sender);
        *self.transport.write() = Some(sender.clone());
        let sender_clone = sender.clone();
        tokio::spawn(async move {
            while let Some(data) = rx.recv().await {
                if let Err(e) = sender_clone.send(data).await {
                    error!("Send error: {}", e);
                    break;
                }
            }
        });

        // Send HELLO
        let hello = Message::Hello(HelloMessage {
            version: PROTOCOL_VERSION,
            name: self.name.clone(),
            features: self.hello_features(),
            capabilities: None,
            token: self.token.clone(),
        });

        self.send_message(&hello).await?;

        // Wait for WELCOME with timeout
        let welcome_timeout = Duration::from_secs(10);
        let deadline = tokio::time::Instant::now() + welcome_timeout;

        loop {
            match tokio::time::timeout_at(deadline, receiver.recv()).await {
                Ok(Some(TransportEvent::Data(data))) => match codec::decode(&data) {
                    Ok((Message::Welcome(welcome), _)) => {
                        *self.session_id.write() = Some(welcome.session.clone());
                        *self.connected.write() = true;
                        self.pending_gets.welcome(&welcome.features);

                        self.clock.write().process_sync(
                            clasp_core::time::now(),
                            welcome.time,
                            welcome.time,
                            clasp_core::time::now(),
                        );

                        info!("Reconnected, session: {}", welcome.session);
                        break;
                    }
                    Ok((msg, _)) => {
                        if let Some(refused) = self.refusal(&msg) {
                            return Err(refused);
                        }
                        debug!("Received during reconnect handshake: {:?}", msg);
                    }
                    Err(e) => {
                        warn!("Decode error during reconnect: {}", e);
                    }
                },
                Ok(Some(TransportEvent::Error(e))) => {
                    return Err(ClientError::ConnectionFailed(e));
                }
                Ok(Some(TransportEvent::Disconnected { reason })) => {
                    return Err(ClientError::ConnectionFailed(
                        reason.unwrap_or_else(|| "Disconnected".to_string()),
                    ));
                }
                Ok(None) => {
                    return Err(ClientError::ConnectionFailed(
                        "Connection closed".to_string(),
                    ));
                }
                Err(_) => {
                    return Err(ClientError::Timeout);
                }
                _ => {}
            }
        }

        // Spawn new receiver task
        let params = Arc::clone(&self.params);
        let subscriptions = Arc::clone(&self.subscriptions);
        let pending_gets = Arc::clone(&self.pending_gets);
        let signals = Arc::clone(&self.signals);
        let last_error = Arc::clone(&self.last_error);
        let connected_clone = Arc::clone(&self.connected);
        let reconnect_notify = Arc::clone(&self.reconnect_notify);
        let intentionally_closed = Arc::clone(&self.intentionally_closed);
        let reconnect_enabled = self.reconnect;
        let outbound = self.sender.read().clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                match event {
                    TransportEvent::Data(data) => {
                        if let Ok((msg, _)) = codec::decode(&data) {
                            answer_ping(&msg, outbound.as_ref());
                            handle_message(
                                &msg,
                                &params,
                                &subscriptions,
                                &pending_gets,
                                &signals,
                                &last_error,
                            );
                        }
                    }
                    TransportEvent::Disconnected { reason } => {
                        info!("Disconnected: {:?}", reason);
                        *connected_clone.write() = false;

                        if reconnect_enabled && !intentionally_closed.load(Ordering::SeqCst) {
                            reconnect_notify.notify_one();
                        }
                        break;
                    }
                    TransportEvent::Error(e) => {
                        error!("Error: {}", e);
                    }
                    _ => {}
                }
            }
        });

        Ok(())
    }

    /// Resubscribe to all existing subscriptions after reconnect
    async fn resubscribe_all(&self) -> Result<()> {
        // Collect subscription info first to avoid lifetime issues with DashMap
        let subs: Vec<(u32, String, Option<u64>, SubscribeLimits)> = self
            .subscriptions
            .map
            .iter()
            .map(|entry| {
                let sub = entry.value();
                (
                    *entry.key(),
                    sub.pattern.clone(),
                    sub.resume_option(),
                    sub.limits,
                )
            })
            .collect();

        for (id, pattern, resume, limits) in subs {
            // A resumable subscription asks for what it missed while the
            // connection was down.
            let msg = Message::Subscribe(SubscribeMessage {
                id,
                pattern: pattern.clone(),
                types: vec![],
                options: Some(limits.options(resume)),
            });

            self.send_message(&msg).await?;
            debug!("Resubscribed to {} (id: {})", pattern, id);
        }

        Ok(())
    }

    /// The error to fail a handshake with when `msg` is the router refusing
    /// the token: ERROR 300 (unauthorized) or 302 (expired). It is kept as
    /// the last error too.
    pub(super) fn refusal(&self, msg: &Message) -> Option<ClientError> {
        let Message::Error(error) = msg else {
            return None;
        };
        let refused = error.code == ErrorCode::Unauthorized as u16
            || error.code == ErrorCode::TokenExpired as u16;
        if !refused {
            return None;
        }
        *self.last_error.write() = Some(error.clone());
        Some(ClientError::TokenRefused {
            code: error.code,
            message: error.message.clone(),
        })
    }
}

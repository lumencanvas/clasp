//! The periodic token recheck: every session's token is validated again
//! so a revoked or expired one stops being served.

use super::*;

/// Default period of the token recheck, see [`Router::with_token_recheck`].
pub const DEFAULT_TOKEN_RECHECK_INTERVAL: Duration = Duration::from_secs(15);

impl Router {
    /// Start the task that validates every session's token again each
    /// `token_recheck` period and closes the sessions whose token no longer
    /// holds. See [`with_token_recheck`](Self::with_token_recheck).
    pub(super) fn start_token_recheck_task(&self, validator: Arc<dyn TokenValidator>) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let presence = Arc::clone(&self.presence);
        let running = Arc::clone(&self.running);
        // A period too long for the timer is as good as never.
        let period = self.token_recheck.min(Duration::from_secs(365 * 24 * 3600));
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut strikes = std::collections::HashMap::new();

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = ticker.tick() => {}
                }

                if !*running.read() {
                    break;
                }

                revalidate_session_tokens(
                    &validator,
                    &sessions,
                    &subscriptions,
                    &bus_interest,
                    &p2p_capabilities,
                    &presence,
                    &mut strikes,
                )
                .await;
            }

            debug!("Token recheck task stopped");
        });
    }
}

/// Why a session's token no longer holds, as the error code and message to
/// close it with, or `None` if it still grants exactly the session's scopes.
pub(super) fn token_recheck_verdict(
    session: &Session,
    result: &ValidationResult,
) -> Option<(u16, String)> {
    match result {
        ValidationResult::Valid(info) => {
            if info.is_expired() {
                return Some((302, "Token has expired".to_string()));
            }
            let mut granted: Vec<&str> = info.scopes.iter().map(|s| s.as_str()).collect();
            let mut held: Vec<&str> = session.scopes().iter().map(|s| s.as_str()).collect();
            granted.sort_unstable();
            held.sort_unstable();
            if granted != held {
                return Some((
                    301,
                    "Token scopes changed; reconnect to use the new scopes".to_string(),
                ));
            }
            None
        }
        ValidationResult::Expired => Some((302, "Token has expired".to_string())),
        ValidationResult::Invalid(reason) => {
            Some((300, format!("Token is no longer valid: {}", reason)))
        }
        ValidationResult::NotMyToken => Some((300, "Token is no longer recognized".to_string())),
        // No verdict: the session keeps its token until a pass can check it.
        ValidationResult::Unavailable(_) => None,
    }
}

/// Consecutive passes a token must be reported invalid or unknown before its
/// session is closed, so one wrong answer (a validator that reports a store
/// error as `Invalid` rather than `Unavailable`) does not close every
/// session it serves.
pub(super) const TOKEN_INVALID_STRIKES: u32 = 2;

/// Validate every authenticated session's token again and close the ones
/// that no longer hold (see [`token_recheck_verdict`]).
///
/// An expired token or changed scopes close the session on the first pass.
/// An invalid or unknown token (error 300) does so only on the
/// [`TOKEN_INVALID_STRIKES`]th consecutive pass; `strikes` carries the count
/// between passes and forgets sessions that pass or are gone.
///
/// Validators are synchronous and some verify signatures, so the pass runs
/// on the blocking pool, and each distinct token is validated once however
/// many sessions share it. Sessions are torn down here, the same way the idle
/// sweep does it, so nothing is routed to them once the pass returns.
pub(super) async fn revalidate_session_tokens(
    validator: &Arc<dyn TokenValidator>,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
    strikes: &mut std::collections::HashMap<SessionId, u32>,
) {
    let held: Vec<Arc<Session>> = sessions
        .iter()
        .filter(|entry| entry.value().token.is_some())
        .map(|entry| Arc::clone(entry.value()))
        .collect();
    if held.is_empty() {
        strikes.clear();
        return;
    }

    let validator = Arc::clone(validator);
    let verdicts = tokio::task::spawn_blocking(move || {
        let mut results: std::collections::HashMap<String, ValidationResult> =
            std::collections::HashMap::new();
        let mut verdicts = Vec::new();
        for session in held {
            let Some(token) = session.token.as_deref() else {
                continue;
            };
            let result = results
                .entry(token.to_string())
                .or_insert_with(|| validator.validate(token));
            if let Some(verdict) = token_recheck_verdict(&session, result) {
                verdicts.push((session, verdict));
            }
        }
        verdicts
    })
    .await;
    let verdicts = match verdicts {
        Ok(verdicts) => verdicts,
        Err(e) => {
            error!("Token recheck pass failed: {}", e);
            return;
        }
    };

    // Only sessions reported invalid again keep their count.
    let mut previous = std::mem::take(strikes);
    let mut closing = Vec::new();
    for (session, (code, message)) in verdicts {
        if code == 300 {
            let count = previous.remove(&session.id).unwrap_or(0) + 1;
            if count < TOKEN_INVALID_STRIKES {
                debug!(
                    "Session {}: token reported invalid ({}); closing if it is again",
                    session.id, message
                );
                strikes.insert(session.id.clone(), count);
                continue;
            }
        }
        closing.push((session, (code, message)));
    }

    for (session, (code, message)) in closing {
        warn!(
            "Closing session {}: token recheck failed ({}): {}",
            session.id, code, message
        );
        #[cfg(feature = "metrics")]
        metrics::counter!("clasp_token_recheck_closed_total", "code" => code.to_string())
            .increment(1);
        // Already gone (closed by the client meanwhile): nothing to do.
        if teardown_session(
            &session.id,
            sessions,
            subscriptions,
            bus_interest,
            p2p_capabilities,
            presence,
        )
        .await
        .is_some()
        {
            close_evicted(&session, code, message).await;
        }
    }
}

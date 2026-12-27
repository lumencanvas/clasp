//! Opening a session on a server, shared by the driver and by browsing:
//! the client, the endpoint with the security asked for, the user, and
//! a task that drives the session and says when it is up or lost.
//!
//! What the library logs on the way is kept quiet: everything it would
//! say comes back as a status, which the gateway reports in `_status`
//! and its own log, and some of it misleads (an error for the missing
//! certificate of a client that needs none, a warning for each clean
//! close). `RUST_LOG` naming `opcua` lets the library speak.

use futures::StreamExt;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tracing::instrument::WithSubscriber;
use tracing::subscriber::NoSubscriber;
use tracing::Dispatch;
use ua::client::transport::TcpConnector;
use ua::client::{
    Client, ClientBuilder, IdentityToken, Password, Session, SessionEventLoop, SessionPollResult,
};
use ua::crypto::{CertificateStore, CertificateStoreConfig};
use ua::types::{Error, UserTokenType};

use super::trust::{self, Complaint, Trust};
use super::value::name;
use super::{endpoint, Settings};
use crate::driver::DriverError;

/// Statuses that mean the connection, not the request, failed.
const LINK_STATUSES: &[&str] = &[
    "BadTimeout",
    "BadRequestTimeout",
    "BadCommunicationError",
    "BadConnectionClosed",
    "BadConnectionRejected",
    "BadNotConnected",
    "BadDisconnect",
    "BadServerHalted",
    "BadServerNotConnected",
    "BadSecureChannelClosed",
    "BadSecureChannelIdInvalid",
    "BadSessionClosed",
    "BadSessionIdInvalid",
    "BadSessionNotActivated",
    "BadShutdown",
    "BadTcpInternalError",
    "BadNoCommunication",
];

/// Whether the library's own logs are wanted: `RUST_LOG` names it.
fn loud() -> bool {
    static LOUD: OnceLock<bool> = OnceLock::new();
    *LOUD.get_or_init(|| std::env::var("RUST_LOG").is_ok_and(|v| v.contains("opcua")))
}

/// Run `f` without the library's logs, unless they are wanted.
fn hushed<T>(f: impl FnOnce() -> T) -> T {
    if loud() {
        f()
    } else {
        tracing::dispatcher::with_default(&Dispatch::new(NoSubscriber::default()), f)
    }
}

/// Await `future` without the library's logs, unless they are wanted.
async fn hushed_async<F: Future>(future: F) -> F::Output {
    if loud() {
        future.await
    } else {
        future.with_subscriber(NoSubscriber::default()).await
    }
}

/// An error as its status name, with the library's context if it gave any.
pub(super) fn words(error: &Error) -> String {
    let status = name(error.status());
    let text = error.to_string();
    match text.split_once("): ") {
        Some((_, context)) if !context.is_empty() => format!("{status}: {context}"),
        _ => status,
    }
}

/// Whether an error lost the connection or only failed the request.
pub(super) fn classify(error: Error) -> DriverError {
    if LINK_STATUSES.contains(&name(error.status()).as_str()) {
        DriverError::Link(words(&error))
    } else {
        DriverError::Device(words(&error))
    }
}

/// A session that is up, and the task driving it. Dropping it stops the
/// task, which closes the connection.
pub(super) struct Live {
    pub session: Arc<Session>,
    watcher: JoinHandle<()>,
}

impl Live {
    /// Close the session politely, waiting at most 2 seconds.
    pub async fn close(self) {
        let close = tokio::time::timeout(Duration::from_secs(2), self.session.disconnect());
        let _ = hushed_async(close).await;
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

/// Called once with why the session was lost, after it was up.
pub(super) type OnLost = Box<dyn FnOnce(String) + Send>;

/// Open a session on the server `settings` names, with `client` (see
/// [`build_client`]). Fails with words that say what to do; `on_lost` is
/// called if the session goes after it was up.
pub(super) async fn open(
    client: &mut Client,
    settings: &Settings,
    complaint: &Complaint,
    on_lost: OnLost,
) -> Result<Live, String> {
    *complaint.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let endpoints = hushed_async(client.get_server_endpoints_from_url(settings.url.as_str()))
        .await
        .map_err(|e| format!("could not reach {}: {}", settings.url, words(&e)))?;
    let token = if settings.user.is_some() {
        UserTokenType::UserName
    } else {
        UserTokenType::Anonymous
    };
    let endpoint = endpoint::pick(
        &endpoints,
        &settings.url,
        settings.policy,
        settings.mode,
        token,
    )?;
    let identity = match &settings.user {
        Some((user, password)) => {
            IdentityToken::UserName(user.clone(), Password::new(password.clone()))
        }
        None => IdentityToken::Anonymous,
    };
    let (session, event_loop) = hushed(|| client.connect_to_endpoint_directly(endpoint, identity))
        .map_err(|e| words(&e))?;
    let (up, is_up) = oneshot::channel();
    let live = Live {
        session,
        watcher: tokio::spawn(hushed_async(watch(event_loop, up, on_lost))),
    };
    match is_up.await {
        Ok(Ok(())) => Ok(live),
        Ok(Err(status)) => Err(explain(settings, complaint, status)),
        Err(_) => Err("the session ended".into()),
    }
}

/// Why the session did not come up, in words that say what to do.
fn explain(settings: &Settings, complaint: &Complaint, status: String) -> String {
    if let Some(why) = complaint.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return why;
    }
    let pki = settings.pki_dir.display();
    match status.as_str() {
        "BadCertificateUntrusted" | "BadSecurityChecksFailed"
            if settings.trust == Trust::Listed =>
        {
            format!(
                "the server's certificate is not trusted yet: check it, then move it \
                 from {pki}/rejected/certs to {pki}/trusted/certs ({status})"
            )
        }
        "BadIdentityTokenRejected" | "BadIdentityTokenInvalid" | "BadUserAccessDenied" => {
            format!("the server refused the user name or password ({status})")
        }
        _ => status,
    }
}

/// Drive the session's event loop, saying when it is up, and when it is
/// lost after that.
async fn watch(
    event_loop: SessionEventLoop<TcpConnector>,
    up: oneshot::Sender<Result<(), String>>,
    on_lost: OnLost,
) {
    let mut stream = Box::pin(event_loop.enter());
    let mut up = Some(up);
    let why = loop {
        match stream.next().await {
            Some(Ok(SessionPollResult::Reconnected(_))) => {
                if let Some(up) = up.take() {
                    let _ = up.send(Ok(()));
                }
            }
            Some(Ok(
                SessionPollResult::ConnectionLost(status)
                | SessionPollResult::ReconnectFailed(status),
            )) => break name(status),
            Some(Ok(_)) => {}
            Some(Err(status)) => break name(status),
            None => break "the session ended".to_string(),
        }
    };
    match up.take() {
        Some(up) => {
            let _ = up.send(Err(why));
        }
        None => on_lost(why),
    }
}

/// The client for `settings`: no certificate of its own unless it signs,
/// encrypts or sends a password, and the server's certificate checked as
/// `trust` says.
pub(super) fn build_client(settings: &Settings, complaint: &Complaint) -> Result<Client, String> {
    let builder = ClientBuilder::new()
        .application_name("CLASP industrial gateway")
        .application_uri("urn:clasp:industrial")
        .product_uri("urn:clasp:industrial")
        .pki_dir(&settings.pki_dir)
        .create_sample_keypair(true)
        .session_retry_limit(0)
        .recreate_subscriptions(false)
        .request_timeout(settings.timeout)
        .keep_alive_interval(Duration::from_secs(5))
        .max_failed_keep_alive_count(3);
    if !settings.needs_identity() {
        // Nothing to sign, encrypt or send a password for: no certificate
        // of our own, and nothing written to the PKI directory.
        let store = CertificateStore::new_in_memory(CertificateStoreConfig::default());
        return Ok(Client::new_with_certificate_store(
            builder.into_config(),
            store,
        ));
    }
    let builder = match settings.trust {
        Trust::Any => builder.trust_server_certs(true).verify_server_certs(false),
        Trust::Listed => builder.trust_server_certs(false).verify_server_certs(true),
        Trust::First => builder.certificate_validator(trust::pinning(
            trust::pinned_file(&settings.pki_dir, &settings.url),
            Arc::clone(complaint),
        )),
    };
    builder
        .client()
        .map_err(|errors| format!("the OPC UA client: {}", errors.join("; ")))
}

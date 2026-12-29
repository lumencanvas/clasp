//! The association with one IED, on a thread of its own.
//!
//! The kit's client blocks, so a thread holds it and runs the gateway's
//! requests in turn. Between them, while reports are on, it waits a short
//! while for what the IED sends unasked and passes each report on. A
//! panic in the client is caught and taken as a lost connection.

use iec61850_kit::client::{Client, ClientConfig, Report, Unsolicited};
use std::any::Any;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::time::Duration;
use tokio::sync::{mpsc as async_mpsc, oneshot};

use super::association::Addressing;
use crate::driver::DriverError;

/// How long the thread waits for a report before it looks for requests.
const LISTEN: Duration = Duration::from_millis(20);

type Job = Box<dyn FnOnce(&mut Conn) + Send>;

/// What the thread hears from the IED unasked.
pub(super) enum Heard {
    Report(Box<Report>),
    /// The connection is gone, and why.
    Lost(String),
}

/// The thread with the association.
pub(super) struct Link {
    jobs: mpsc::Sender<Job>,
}

pub(super) struct Conn {
    client: Option<Client>,
    /// Reports go here while the gateway listens.
    heard: async_mpsc::UnboundedSender<Heard>,
    pub listening: bool,
}

impl Link {
    /// Connect to `addr` on a new thread. Reports go to `heard`.
    pub async fn open(
        addr: &str,
        timeout: Duration,
        addressing: &Addressing,
        heard: async_mpsc::UnboundedSender<Heard>,
    ) -> Result<Link, DriverError> {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let conn = Conn {
            client: None,
            heard,
            listening: false,
        };
        std::thread::Builder::new()
            .name(format!("iec61850 {addr}"))
            .spawn(move || serve(conn, &inbox))
            .map_err(|e| DriverError::Link(format!("starting the IEC 61850 thread: {e}")))?;
        let link = Link { jobs };
        let addr = addr.to_string();
        let config = config(timeout, addressing);
        link.run(move |conn| {
            let client = catch_unwind(|| Client::connect_with(&addr, &config))
                .map_err(|p| format!("connecting to {addr}: {}", panic_text(&p)))?
                .map_err(|e| format!("connecting to {addr}: {e}"))?;
            conn.client = Some(client);
            Ok(())
        })
        .await?
        .map_err(DriverError::Link)?;
        Ok(link)
    }

    /// Run `f` on the thread, with the connection.
    pub async fn run<T, F>(&self, f: F) -> Result<T, DriverError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Conn) -> T + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |conn: &mut Conn| {
            let _ = tx.send(f(conn));
        });
        let stopped = || DriverError::Link("the IEC 61850 thread stopped".into());
        self.jobs.send(job).map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())
    }

    /// Run `f` with the client: an error of the connection lets it go.
    pub async fn call<T, F>(&self, f: F) -> Result<T, DriverError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Client) -> iec61850_kit::Result<T> + Send + 'static,
    {
        self.run(move |conn| conn.call(f)).await?
    }
}

impl Conn {
    pub fn call<T>(
        &mut self,
        f: impl FnOnce(&mut Client) -> iec61850_kit::Result<T>,
    ) -> Result<T, DriverError> {
        let Some(client) = self.client.as_mut() else {
            return Err(DriverError::Link("not connected".into()));
        };
        match catch_unwind(AssertUnwindSafe(|| f(client))) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => {
                let e = failed(e);
                if matches!(e, DriverError::Link(_)) {
                    self.client = None;
                }
                Err(e)
            }
            Err(panic) => {
                self.client = None;
                Err(DriverError::Link(format!(
                    "the IEC 61850 client failed on what the IED sent: {}",
                    panic_text(&panic)
                )))
            }
        }
    }

    /// Pass on the reports the client took in during a job. The client
    /// keeps only so many, so they are not left waiting for the next
    /// listen.
    fn pass_on(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        while let Ok(Ok(Some(report))) =
            catch_unwind(AssertUnwindSafe(|| client.next_report(Duration::ZERO)))
        {
            let _ = self.heard.send(Heard::Report(Box::new(report)));
        }
    }

    /// Pass on what the IED sent while the gateway listens.
    fn listen(&mut self) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let began = std::time::Instant::now();
        let got = catch_unwind(AssertUnwindSafe(|| client.next_unsolicited(LISTEN)));
        let lost = match got {
            // Nothing, at once: the association has ended (the IED sent
            // an abort or a release), where waiting would spin.
            Ok(Ok(None)) if began.elapsed() < LISTEN / 2 => {
                "the IED ended the association".to_string()
            }
            Ok(Ok(Some(Unsolicited::Report(report)))) => {
                let _ = self.heard.send(Heard::Report(report));
                return;
            }
            // A command termination is the answer to a control, taken
            // there; anything else is not ours.
            Ok(Ok(_)) => return,
            Ok(Err(e)) => match failed(e) {
                DriverError::Link(why) => why,
                DriverError::Device(_) => return,
            },
            Err(panic) => format!(
                "the IEC 61850 client failed on what the IED sent: {}",
                panic_text(&panic)
            ),
        };
        self.client = None;
        self.listening = false;
        let _ = self.heard.send(Heard::Lost(lost));
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(mut client) = self.client.take() {
            let _ = catch_unwind(AssertUnwindSafe(|| client.release()));
        }
    }
}

fn serve(mut conn: Conn, inbox: &mpsc::Receiver<Job>) {
    loop {
        let job = if conn.listening && conn.client.is_some() {
            match inbox.try_recv() {
                Ok(job) => job,
                Err(mpsc::TryRecvError::Empty) => {
                    conn.listen();
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        } else {
            match inbox.recv() {
                Ok(job) => job,
                // Until the gateway lets go.
                Err(_) => return,
            }
        };
        job(&mut conn);
        if conn.listening {
            conn.pass_on();
        }
    }
}

fn config(timeout: Duration, addressing: &Addressing) -> ClientConfig {
    let mut config = ClientConfig {
        connect_timeout: timeout,
        ..ClientConfig::default()
    };
    let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    config.association.connect_timeout_ms = ms;
    config.association.request_timeout_ms = ms;
    addressing.apply(&mut config.association);
    config
}

/// A refusal by the IED kept apart from a failed connection.
pub(super) fn failed(e: iec61850_kit::Error) -> DriverError {
    use iec61850_kit::Error as E;
    match e {
        // A rejected request is a service the IED does not have; the
        // association is fine.
        E::Io(_) | E::Decode { .. } => DriverError::Link(e.to_string()),
        _ => DriverError::Device(e.to_string()),
    }
}

fn panic_text(panic: &Box<dyn Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "a panic".into())
}

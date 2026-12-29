//! Changes of value: a subscription to each object a point reads the
//! present value of, renewed at half its lifetime, and what the device
//! sends of them.
//!
//! A device that sends changes is asked nothing between renewals, so the
//! renewal task also asks it its name every ten seconds: one that went
//! away is seen to within that, not at the next renewal. A point the
//! device stops taking a subscription for turns bad. After a write, and
//! after falling behind the notifications, the points are read afresh: a
//! device sends no change for a write a higher priority overrides.

use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::CovEvent;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{decode, device_object, is_link, said, value, BacnetDriver, Client};
use crate::driver::{DriverError, Reading};

/// How often a device that sends changes is asked whether it is there.
const ALIVE_EVERY: Duration = Duration::from_secs(10);

/// What the renewal task tells the driver.
enum Told {
    /// The device stopped answering.
    Gone(String),
    /// It refused to renew the subscription to an object.
    Refused(ObjectIdentifier, String),
}

/// The subscriptions of a device with `cov` on.
pub(super) struct Cov {
    events: broadcast::Receiver<CovEvent>,
    renewing: Renewal,
    told: mpsc::Receiver<Told>,
    /// Readings to give before waiting: refused subscriptions.
    pending: Vec<(usize, Reading)>,
    /// Points to read before waiting: written since, or all of them after
    /// falling behind the notifications.
    reread: Vec<usize>,
}

/// The renewal task, stopped when dropped: a connection given up on never
/// goes on renewing, holding its socket, by itself.
struct Renewal(JoinHandle<()>);

impl Drop for Renewal {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Cov {
    /// Stop renewing, and wait until the task has let go of the client.
    pub(super) async fn stop(&mut self) {
        self.renewing.0.abort();
        let _ = (&mut self.renewing.0).await;
    }

    /// Read point `index` again before waiting for the next change.
    pub(super) fn reread(&mut self, index: usize) {
        if !self.reread.contains(&index) {
            self.reread.push(index);
        }
    }
}

/// What woke [`BacnetDriver::changes`].
enum Next {
    Event(CovEvent),
    Behind,
    Told(Option<Told>),
    Closed(String),
}

fn refusal(error: &Error) -> String {
    format!("the device refused a COV subscription: {}", said(error))
}

impl BacnetDriver {
    /// Subscribe to every object a point reads the present value of.
    /// Refused subscriptions make their points bad.
    pub(super) async fn subscribe(&mut self) -> Result<(), DriverError> {
        let objects: Vec<ObjectIdentifier> = self.by_object.keys().copied().collect();
        let (process_id, lifetime) = (self.process_id, self.settings.cov_lifetime);
        let me = device_object(&self.settings);
        let link = self.link()?;
        let (client, to) = (Arc::clone(&link.client), link.to);
        let events = client.cov_notifications();
        let mut pending = Vec::new();
        let mut held = Vec::new();
        for object in objects {
            match client
                .subscribe_cov(
                    &to,
                    process_id,
                    object,
                    false,
                    Some(lifetime.as_secs() as u32),
                )
                .await
            {
                Ok(()) => held.push((object, true)),
                Err(e) if is_link(&e) => return Err(self.failed(e)),
                Err(e) => {
                    let why = refusal(&e);
                    for &i in &self.by_object[&object] {
                        pending.push((i, Reading::Bad(why.clone())));
                    }
                    held.push((object, false));
                }
            }
        }
        let (tell, told) = mpsc::channel(16);
        let renewing = Renewal(tokio::spawn(renew(
            Arc::clone(&client),
            to,
            me,
            process_id,
            lifetime,
            held,
            tell,
        )));
        self.link()?.cov = Some(Cov {
            events,
            renewing,
            told,
            pending,
            reread: Vec::new(),
        });
        Ok(())
    }

    /// What the device sends: changes, refused renewals, or that it is
    /// gone. Cancel safe: nothing is taken from a list until it is given.
    pub(super) async fn cov_changes(
        &mut self,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let Some(cov) = self.link.as_mut().and_then(|l| l.cov.as_mut()) else {
            return std::future::pending().await;
        };
        if !cov.pending.is_empty() {
            out.append(&mut cov.pending);
            return Ok(());
        }
        if !cov.reread.is_empty() {
            let indexes = cov.reread.clone();
            self.read_points(&indexes, out).await?;
            if let Some(cov) = self.link.as_mut().and_then(|l| l.cov.as_mut()) {
                cov.reread.retain(|i| !indexes.contains(i));
            }
            return Ok(());
        }
        let next = tokio::select! {
            event = cov.events.recv() => match event {
                Ok(event) => Next::Event(event),
                Err(RecvError::Lagged(_)) => Next::Behind,
                Err(e) => Next::Closed(e.to_string()),
            },
            told = cov.told.recv() => Next::Told(told),
        };
        match next {
            Next::Event(event) => {
                self.notified(event, out);
                Ok(())
            }
            Next::Behind => {
                // Some changes were missed: read every point afresh.
                let all: Vec<usize> = self.by_object.values().flatten().copied().collect();
                if let Some(cov) = self.link.as_mut().and_then(|l| l.cov.as_mut()) {
                    cov.reread = all;
                }
                Ok(())
            }
            Next::Told(Some(Told::Refused(object, why))) => {
                for &i in self.by_object.get(&object).into_iter().flatten() {
                    out.push((i, Reading::Bad(why.clone())));
                }
                Ok(())
            }
            Next::Told(Some(Told::Gone(why))) => Err(self.gone(why)),
            Next::Told(None) => Err(self.gone("COV renewal stopped".into())),
            Next::Closed(why) => Err(self.gone(format!("COV notifications: {why}"))),
        }
    }

    /// The readings a notification gives.
    fn notified(&mut self, event: CovEvent, out: &mut Vec<(usize, Reading)>) {
        let CovEvent::Object(n) = event else { return };
        let n = n.notification;
        if n.subscriber_process_identifier != self.process_id {
            return;
        }
        let Some(indexes) = self.by_object.get(&n.monitored_object_identifier).cloned() else {
            return;
        };
        let mut present = None;
        let mut flags = None;
        for v in &n.list_of_values {
            match v.property_identifier {
                PropertyIdentifier::PRESENT_VALUE => present = Some(decode(&v.value)),
                PropertyIdentifier::STATUS_FLAGS => flags = decode(&v.value).ok(),
                _ => {}
            }
        }
        let Some(present) = present else { return };
        for i in indexes {
            let spot = &mut self.spots[i];
            let reading = match &present {
                Ok(value) => {
                    spot.seen = Some(value.clone());
                    let reading = value::reading(value, &spot.source, spot.kind);
                    match &flags {
                        Some(flags) if self.settings.status_flags && spot.source.flagged() => {
                            value::judged(reading, flags)
                        }
                        _ => reading,
                    }
                }
                Err(why) => Reading::Bad(why.clone()),
            };
            out.push((i, reading));
        }
    }
}

/// Renew each subscription at half its lifetime, and ask the device its
/// name every [`ALIVE_EVERY`] between. `held` is each object with whether
/// the device took its subscription; a refused one is asked for again.
async fn renew(
    client: Arc<Client>,
    to: [u8; 6],
    me: ObjectIdentifier,
    process_id: u32,
    lifetime: Duration,
    mut held: Vec<(ObjectIdentifier, bool)>,
    tell: mpsc::Sender<Told>,
) {
    let half = lifetime / 2;
    let mut renew_at = Instant::now() + half;
    loop {
        tokio::time::sleep_until(renew_at.min(Instant::now() + ALIVE_EVERY)).await;
        if Instant::now() < renew_at {
            // Any answer, a refusal too, says it is there.
            if let Err(e) = client
                .read_property(&to, me, PropertyIdentifier::OBJECT_NAME, None)
                .await
            {
                if is_link(&e) {
                    let _ = tell.send(Told::Gone(said(&e))).await;
                    return;
                }
            }
            continue;
        }
        renew_at = Instant::now() + half;
        for (object, taken) in held.iter_mut() {
            let renewed = client
                .subscribe_cov(
                    &to,
                    process_id,
                    *object,
                    false,
                    Some(lifetime.as_secs() as u32),
                )
                .await;
            match renewed {
                // The device sends the value with its first notification.
                Ok(()) => *taken = true,
                Err(e) if is_link(&e) => {
                    let why = format!("renewing a COV subscription: {}", said(&e));
                    let _ = tell.send(Told::Gone(why)).await;
                    return;
                }
                Err(e) => {
                    if std::mem::replace(taken, false) {
                        let _ = tell.send(Told::Refused(*object, refusal(&e))).await;
                    }
                }
            }
        }
    }
}

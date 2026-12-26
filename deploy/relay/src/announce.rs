//! `--announce`: tell the local network the relay is here over mDNS, as
//! `clasp-router --announce` does, so apps that browse for `_clasp._tcp`
//! (such as those using `clasp-discovery`) find it without an address.

use anyhow::Result;
use clasp_discovery::mdns::ServiceAdvertiser;

/// Start announcing `name` on `port`. The announcement lasts as long as the
/// returned advertiser.
pub fn start(name: &str, port: u16) -> Result<ServiceAdvertiser> {
    let mut advertiser = ServiceAdvertiser::new()?;
    advertiser.advertise(name, port, &["param", "event", "stream"])?;
    tracing::info!("Announcing '{}' on the local network (mDNS)", name);
    Ok(advertiser)
}

//! The NATS outage flag.

use super::{Cli, RelayConfig};
use clap::Parser;

fn config(args: &[&str]) -> Result<RelayConfig, clap::Error> {
    let mut all = vec!["clasp-relay"];
    all.extend_from_slice(args);
    Cli::try_parse_from(all).map(|cli| RelayConfig::try_from(cli).unwrap())
}

#[test]
fn max_event_age_is_unset_by_default_and_takes_one_second_to_an_hour() {
    assert_eq!(config(&[]).unwrap().nats_max_event_age, None);
    let set = config(&["--nats-url", "nats://n:4222", "--nats-max-event-age", "30"]).unwrap();
    assert_eq!(set.nats_max_event_age, Some(30));
    assert!(set.validate_cluster().is_ok());
    assert!(config(&["--nats-max-event-age", "0"]).is_err());
    assert!(config(&["--nats-max-event-age", "3601"]).is_err());
}

#[test]
fn max_event_age_without_a_nats_url_is_refused() {
    let mut config = config(&["--nats-max-event-age", "30"]).unwrap();
    // NATS_URL in the environment would fill it in.
    config.nats_url = None;
    assert!(config.validate_cluster().is_err());
}

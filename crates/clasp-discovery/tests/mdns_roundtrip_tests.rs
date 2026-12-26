//! An advertised service is found by browsing for it. Ignored by default:
//! it needs multicast on a network interface, which CI runners may not
//! have. Run it with `cargo test -p clasp-discovery --test
//! mdns_roundtrip_tests -- --ignored`.

#![cfg(feature = "mdns")]

use std::time::{Duration, Instant};

use clasp_discovery::mdns::ServiceAdvertiser;
use mdns_sd::{ServiceDaemon, ServiceEvent};

#[test]
#[ignore = "needs multicast on a network interface"]
fn an_advertised_service_is_found_by_browsing() {
    let name = format!("roundtrip-{}", std::process::id());
    let mut advertiser = ServiceAdvertiser::new().unwrap();
    advertiser.advertise(&name, 47_391, &["param"]).unwrap();

    let browser = ServiceDaemon::new().unwrap();
    let events = browser.browse("_clasp._tcp.local.").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut found = None;
    while Instant::now() < deadline {
        if let Ok(ServiceEvent::ServiceResolved(info)) =
            events.recv_timeout(Duration::from_millis(500))
        {
            if info.get_fullname().starts_with(&name) {
                found = Some((info.get_port(), info.get_addresses().len()));
                break;
            }
        }
    }
    let _ = browser.shutdown();
    let (port, addresses) = found.expect("the service was not found");
    assert_eq!(port, 47_391);
    assert!(
        addresses > 0,
        "it is announced with this machine's addresses"
    );
}

use super::*;

#[test]
fn rustls_is_quiet_unless_the_filter_names_it() {
    let quiet = quiet_dependencies(EnvFilter::new("info")).to_string();
    assert!(quiet.contains("rustls=error"), "{quiet}");
    let named = quiet_dependencies(EnvFilter::new("info,rustls=debug")).to_string();
    assert!(named.contains("rustls=debug"), "{named}");
    assert!(!named.contains("rustls=error"), "{named}");
}

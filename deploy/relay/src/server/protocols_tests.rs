use super::*;

#[test]
fn queued_bytes_below_the_minimum_is_refused() {
    let err = websocket_config(1024).unwrap_err().to_string();
    assert!(err.contains("--max-queued-bytes"), "{err}");
    assert!(websocket_config(MIN_QUEUED_BYTES).is_ok());
}

#[test]
fn the_reliable_bound_is_never_below_the_droppable_one() {
    let defaults = clasp_router::WebSocketConfig::default();

    let small = websocket_config(256 * 1024).unwrap();
    assert_eq!(small.max_queued_bytes, 256 * 1024);
    assert_eq!(small.max_reliable_bytes, defaults.max_reliable_bytes);

    let large = websocket_config(64 * 1024 * 1024).unwrap();
    assert_eq!(large.max_queued_bytes, 64 * 1024 * 1024);
    assert_eq!(large.max_reliable_bytes, 64 * 1024 * 1024);
    assert_eq!(large.write_timeout, defaults.write_timeout);
}

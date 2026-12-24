use super::*;

#[test]
fn queued_bytes_below_the_minimum_is_refused() {
    let err = websocket_config(1024, 256).unwrap_err().to_string();
    assert!(err.contains("--max-queued-bytes"), "{err}");
    assert!(websocket_config(MIN_QUEUED_BYTES, 256).is_ok());
}

#[test]
fn queued_messages_set_the_count_bound() {
    let err = websocket_config(MIN_QUEUED_BYTES, 8)
        .unwrap_err()
        .to_string();
    assert!(err.contains("--max-queued-messages"), "{err}");
    let defaults = clasp_router::WebSocketConfig::default();
    assert_eq!(
        websocket_config(MIN_QUEUED_BYTES, 256)
            .unwrap()
            .channel_buffer_size,
        defaults.channel_buffer_size
    );
    let large = websocket_config(16 * 1024 * 1024, 65_536).unwrap();
    assert_eq!(large.channel_buffer_size, 65_536);
}

#[test]
fn the_reliable_bound_is_never_below_the_droppable_one() {
    let defaults = clasp_router::WebSocketConfig::default();

    let small = websocket_config(256 * 1024, 256).unwrap();
    assert_eq!(small.max_queued_bytes, 256 * 1024);
    assert_eq!(small.max_reliable_bytes, defaults.max_reliable_bytes);

    let large = websocket_config(64 * 1024 * 1024, 256).unwrap();
    assert_eq!(large.max_queued_bytes, 64 * 1024 * 1024);
    assert_eq!(large.max_reliable_bytes, 64 * 1024 * 1024);
    assert_eq!(large.write_timeout, defaults.write_timeout);
}

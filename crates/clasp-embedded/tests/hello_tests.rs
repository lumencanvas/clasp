//! The HELLO the embedded client sends.

use clasp_embedded::encode_hello;

#[test]
fn hello_lists_every_signal_type_and_asks_for_no_acks() {
    let mut buf = [0u8; 64];
    let n = encode_hello(&mut buf, "dev");
    assert!(n > 3);
    // Message type, version, then the feature byte: param, event, stream,
    // gesture, timeline (0xF8) and noack (0x02).
    assert_eq!(buf[2], 0xFA);
    match clasp_core::codec::decode_message(&buf[..n]).unwrap() {
        clasp_core::Message::Hello(hello) => {
            assert!(hello.features.iter().any(|f| f == "noack"));
            assert_eq!(hello.name, "dev");
        }
        other => panic!("expected HELLO, got {other:?}"),
    }
}

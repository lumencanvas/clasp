//! Clients that connect without a password, on a server given anonymous
//! scopes and on one that is not.

use super::*;

const BUCK: &str = "read:/mqtt/buck/**,write:/mqtt/buck/**";

/// A harness whose server lets clients without a password in with `scopes`.
async fn anonymous_harness(scopes: Option<&str>) -> AuthHarness {
    let scopes = scopes.map(|s| s.split(',').map(str::to_string).collect());
    auth_harness_with("read:/mqtt/**,write:/mqtt/**", None, move |mut adapter| {
        adapter.config.anonymous_scopes = scopes;
        adapter
    })
    .await
}

/// CONNECT with `password` (no login at all when None) and return the
/// CONNACK code.
async fn connect_as(
    addr: &str,
    password: Option<&str>,
) -> (TcpStream, BytesMut, ConnectReturnCode) {
    let mut stream = raw(addr).await;
    let mut connect = mqttbytes::v4::Connect::new("anon");
    if let Some(password) = password {
        connect.set_login("user", password);
    }
    let mut buf = BytesMut::new();
    connect.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    let mut read = BytesMut::new();
    match next_packet(&mut stream, &mut read).await {
        Some(Packet::ConnAck(ack)) => (stream, read, ack.code),
        other => panic!("expected CONNACK, got {other:?}"),
    }
}

#[tokio::test]
async fn a_client_without_a_password_gets_the_anonymous_scopes() {
    let h = anonymous_harness(Some(BUCK)).await;
    let (mut stream, mut read, code) = connect_as(&h.addr, None).await;
    assert_eq!(code, ConnectReturnCode::Success);

    assert!(subscribe(&mut stream, &mut read, "buck/#").await);
    assert!(!subscribe(&mut stream, &mut read, "other/#").await);
    publish(&mut stream, &mut read, "buck/x").await;
    publish(&mut stream, &mut read, "other/x").await;
    assert!(h.state.get("/mqtt/buck/x").is_some());
    assert!(h.state.get("/mqtt/other/x").is_none());
}

/// An empty password is no password: a client library that always sends
/// a login still gets in.
#[tokio::test]
async fn an_empty_password_is_taken_as_none() {
    let h = anonymous_harness(Some(BUCK)).await;
    let (mut stream, mut read, code) = connect_as(&h.addr, Some("")).await;
    assert_eq!(code, ConnectReturnCode::Success);
    publish(&mut stream, &mut read, "buck/y").await;
    assert!(h.state.get("/mqtt/buck/y").is_some());
}

#[tokio::test]
async fn without_anonymous_scopes_a_client_needs_a_token() {
    let h = anonymous_harness(None).await;
    let (_, _, code) = connect_as(&h.addr, None).await;
    assert_eq!(code, ConnectReturnCode::BadUserNamePassword);
}

/// A password is still checked as a token: a wrong one is refused, not
/// let in as anonymous, and a right one keeps its own scopes.
#[tokio::test]
async fn a_password_is_still_held_to_its_token() {
    let h = anonymous_harness(Some(BUCK)).await;
    let (_, _, code) = connect_as(&h.addr, Some("cpsk_wrongwrongwrongwrongwrongwrong")).await;
    assert_eq!(code, ConnectReturnCode::BadUserNamePassword);

    let (mut stream, mut read) = connect(&h.addr).await;
    publish(&mut stream, &mut read, "other/z").await;
    assert!(h.state.get("/mqtt/other/z").is_some());
}

#[tokio::test]
async fn an_anonymous_session_has_no_token_to_recheck() {
    let h = anonymous_harness(Some(BUCK)).await;
    let (_stream, _read, code) = connect_as(&h.addr, None).await;
    assert_eq!(code, ConnectReturnCode::Success);
    let session = h
        .sessions
        .iter()
        .map(|entry| Arc::clone(entry.value()))
        .find(|s| s.subject.as_deref() == Some(login::ANONYMOUS_SUBJECT))
        .expect("anonymous session registered");
    assert!(session.token.is_none());
    assert!(session.token_expires_at().is_none());
}

/// Scopes that do not parse refuse the client with a code it retries,
/// instead of letting it in with nothing or everything.
#[tokio::test]
async fn invalid_anonymous_scopes_refuse_the_client() {
    let h = anonymous_harness(Some("nonsense")).await;
    let (_, _, code) = connect_as(&h.addr, None).await;
    assert_eq!(code, ConnectReturnCode::ServiceUnavailable);
}

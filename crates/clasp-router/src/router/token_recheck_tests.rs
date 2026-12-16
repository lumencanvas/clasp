//! The token recheck closes sessions whose token no longer holds.

use super::peer_harness::*;
use super::token_recheck::{revalidate_session_tokens, token_recheck_verdict};
use super::*;
use clasp_core::SubscribeMessage;
use std::sync::atomic::Ordering;

async fn recheck(router: &Router, strikes: &mut std::collections::HashMap<SessionId, u32>) {
    revalidate_session_tokens(
        router.token_validator.as_ref().unwrap(),
        &router.sessions,
        &router.subscriptions,
        &router.bus_interest,
        &router.p2p_capabilities,
        &router.presence,
        strikes,
    )
    .await;
}

/// A token revoked after HELLO must stop being served: the session, its
/// subscriptions and its connection go on the next recheck, and a session
/// whose token still holds is left alone.
#[tokio::test]
async fn a_revoked_token_closes_its_session_on_recheck() {
    let router = authenticated_router(&[
        (TOKEN_A, "read:/**,write:/**", None),
        (TOKEN_B, "read:/**,write:/**", None),
    ]);
    let revoked = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    let kept = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
    revoked
        .send(Message::Subscribe(SubscribeMessage {
            id: 1,
            pattern: "/a/**".to_string(),
            types: vec![],
            options: None,
        }))
        .await;
    assert!(eventually(|| router.subscriptions.len() == 1).await);
    let mut strikes = std::collections::HashMap::new();

    recheck(&router, &mut strikes).await;
    assert_eq!(router.sessions.len(), 2, "valid tokens must not be closed");

    assert!(router.cpsk_validator().unwrap().revoke(TOKEN_A));
    // One failed lookup could be a store error: the session is kept...
    recheck(&router, &mut strikes).await;
    assert_eq!(router.sessions.len(), 2);
    assert_eq!(last_error(&revoked), None);
    // ...and closed when the token is reported invalid again.
    recheck(&router, &mut strikes).await;

    assert_eq!(router.sessions.len(), 1);
    assert_eq!(router.subscriptions.len(), 0);
    assert_eq!(last_error(&revoked), Some(300));
    assert!(eventually(|| revoked.inbound.is_closed()).await);
    assert!(
        revoked.closes.load(Ordering::SeqCst) >= 1,
        "transport closed"
    );
    assert!(!kept.inbound.is_closed());
    assert_eq!(last_error(&kept), None);
}

/// A token re-registered with different scopes closes the session, so the
/// client reconnects under the new scopes instead of keeping the old ones.
#[tokio::test]
async fn a_token_whose_scopes_changed_closes_its_session() {
    let router = authenticated_router(&[(TOKEN_A, "read:/**,write:/**", None)]);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;

    router.cpsk_validator().unwrap().register(
        TOKEN_A.to_string(),
        clasp_core::TokenInfo::new(
            TOKEN_A.to_string(),
            clasp_core::security::parse_scopes("read:/public/**").unwrap(),
        ),
    );
    recheck(&router, &mut std::collections::HashMap::new()).await;

    assert_eq!(router.sessions.len(), 0);
    assert_eq!(last_error(&peer), Some(301));
    assert!(eventually(|| peer.inbound.is_closed()).await);
}

/// A token reported invalid once and valid on the next pass (a store
/// that failed one lookup) starts over: a later single failure does not
/// close the session.
#[tokio::test]
async fn one_invalid_report_between_valid_ones_keeps_the_session() {
    let router = authenticated_router(&[(TOKEN_A, "read:/**", None)]);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    let cpsk = router.cpsk_validator().unwrap();
    let info = || {
        clasp_core::TokenInfo::new(
            TOKEN_A.to_string(),
            clasp_core::security::parse_scopes("read:/**").unwrap(),
        )
    };
    let mut strikes = std::collections::HashMap::new();

    cpsk.revoke(TOKEN_A);
    recheck(&router, &mut strikes).await;
    cpsk.register(TOKEN_A.to_string(), info());
    recheck(&router, &mut strikes).await;
    cpsk.revoke(TOKEN_A);
    recheck(&router, &mut strikes).await;

    assert_eq!(router.sessions.len(), 1);
    assert!(!peer.inbound.is_closed());
}

/// The same scopes in another order are the same grant.
#[test]
fn scope_order_does_not_count_as_a_change() {
    let mut session = Session::stub(None);
    session.set_authenticated(
        TOKEN_A.to_string(),
        None,
        clasp_core::security::parse_scopes("read:/a/**,write:/b/**").unwrap(),
    );
    let info = clasp_core::TokenInfo::new(
        TOKEN_A.to_string(),
        clasp_core::security::parse_scopes("write:/b/**,read:/a/**").unwrap(),
    );
    assert_eq!(
        token_recheck_verdict(&session, &ValidationResult::Valid(info)),
        None
    );
}

/// A token that expires mid-session closes the session at its expiry,
/// with no recheck pass involved.
#[tokio::test]
async fn a_session_closes_when_its_token_expires() {
    let router = authenticated_router(&[(
        TOKEN_A,
        "read:/**,write:/**",
        Some(Duration::from_millis(300)),
    )])
    .with_token_recheck(Duration::ZERO);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    assert_eq!(router.sessions.len(), 1);

    assert!(eventually(|| peer.inbound.is_closed()).await);
    assert_eq!(router.sessions.len(), 0);
    assert_eq!(last_error(&peer), Some(302));
}

/// A token with no expiry never trips the expiry timer.
#[tokio::test]
async fn a_token_without_expiry_keeps_its_session() {
    let router = authenticated_router(&[(TOKEN_A, "read:/**", None)]);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!peer.inbound.is_closed());
    assert_eq!(router.sessions.len(), 1);
}

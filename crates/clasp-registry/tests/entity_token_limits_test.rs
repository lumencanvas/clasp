//! Entity tokens are minted offline and carry only the time they were
//! made, so the validator bounds their age: by default 30 days, and a
//! timestamp in the future is refused (it would never grow old). A relay
//! can also require the token to name it as audience.

use clasp_core::security::{TokenValidator, ValidationResult};
use clasp_registry::{
    generate_token, generate_token_for, EntityKeypair, EntityStore, EntityType, EntityValidator,
    MemoryEntityStore,
};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 24 * 3600;

async fn registered() -> (Arc<dyn EntityStore>, EntityKeypair) {
    let store: Arc<dyn EntityStore> = Arc::new(MemoryEntityStore::new());
    let keypair = EntityKeypair::generate().unwrap();
    store
        .create(&keypair.to_entity(EntityType::Device, "device".to_string()))
        .await
        .unwrap();
    (store, keypair)
}

/// A token for `keypair` stamped `timestamp`, signed as `generate_token`
/// signs.
fn token_at(keypair: &EntityKeypair, timestamp: u64) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use ed25519_dalek::Signer;

    let entity_id = keypair.entity_id.as_str().to_string();
    let mut message = entity_id.as_bytes().to_vec();
    message.extend_from_slice(&timestamp.to_be_bytes());
    let payload = clasp_registry::token::EntityTokenPayload {
        entity_id,
        timestamp,
        signature: keypair.signing_key.sign(&message).to_bytes().to_vec(),
        aud: None,
    };
    format!(
        "ent_{}",
        URL_SAFE_NO_PAD.encode(rmp_serde::to_vec(&payload).unwrap())
    )
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn valid(validator: &EntityValidator, token: &str) -> bool {
    matches!(validator.validate(token), ValidationResult::Valid(_))
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_older_than_30_days_are_expired_by_default() {
    let (store, keypair) = registered().await;
    let validator = EntityValidator::new(store);
    assert!(valid(&validator, &token_at(&keypair, now() - 29 * DAY)));
    assert!(matches!(
        validator.validate(&token_at(&keypair, now() - 31 * DAY)),
        ValidationResult::Expired
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_from_the_future_is_refused() {
    let (store, keypair) = registered().await;
    let validator = EntityValidator::new(store);
    // A little clock skew is fine.
    assert!(valid(&validator, &token_at(&keypair, now() + 60)));
    assert!(matches!(
        validator.validate(&token_at(&keypair, now() + DAY)),
        ValidationResult::Invalid(_)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_with_an_audience_takes_only_tokens_for_it() {
    let (store, keypair) = registered().await;
    let strict = EntityValidator::new(Arc::clone(&store)).with_audience(Some("relay-a".into()));
    assert!(valid(
        &strict,
        &generate_token_for(&keypair, Some("relay-a")).unwrap()
    ));
    assert!(!valid(
        &strict,
        &generate_token_for(&keypair, Some("relay-b")).unwrap()
    ));
    assert!(!valid(&strict, &generate_token(&keypair).unwrap()));

    let any = EntityValidator::new(store);
    assert!(valid(
        &any,
        &generate_token_for(&keypair, Some("relay-b")).unwrap()
    ));
    assert!(valid(&any, &generate_token(&keypair).unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_audience_is_signed() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    let (store, keypair) = registered().await;
    let token = generate_token_for(&keypair, Some("relay-b")).unwrap();
    let mut payload = clasp_registry::parse_token(&token).unwrap();
    payload.aud = Some("relay-a".into());
    let forged = format!(
        "ent_{}",
        URL_SAFE_NO_PAD.encode(rmp_serde::to_vec(&payload).unwrap())
    );
    let strict = EntityValidator::new(store).with_audience(Some("relay-a".into()));
    assert!(!valid(&strict, &forged));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_minted_before_audiences_still_validates() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    let (store, keypair) = registered().await;
    // Older mints wrote three fields: drop the trailing `aud: None` (nil)
    // and shrink the array header from four elements to three.
    let token = generate_token(&keypair).unwrap();
    let mut bytes = URL_SAFE_NO_PAD.decode(&token[4..]).unwrap();
    assert_eq!((bytes[0], bytes.last().copied()), (0x94, Some(0xc0)));
    bytes[0] = 0x93;
    bytes.pop();
    let old = format!("ent_{}", URL_SAFE_NO_PAD.encode(&bytes));
    assert!(valid(&EntityValidator::new(store), &old));
}

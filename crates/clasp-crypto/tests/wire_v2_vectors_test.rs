//! Shared vectors of wire format v2, checked here and by the JS suite
//! (`bindings/js/packages/clasp-crypto/tests/wire-v2-vectors.test.ts`), so
//! the two implementations build the same bytes and accept each other's
//! signatures.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use clasp_crypto::{primitives, wire};
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/e2e-v2.json");

struct Fixed {
    identity: Vec<u8>,
    aes_key: Vec<u8>,
    iv: Vec<u8>,
}

fn fixed() -> Fixed {
    Fixed {
        identity: vec![0x11; 32],
        aes_key: vec![0x22; 32],
        iv: vec![0x33; 12],
    }
}

fn computed() -> Value {
    let f = fixed();
    let announce = wire::announce_input("/rooms/r1", "alice", 1_765_400_000_000, "ab12 cd34", None);
    let proof = wire::password_proof("hunter2", &announce);
    let signed = wire::announce_input(
        "/rooms/r1",
        "alice",
        1_765_400_000_000,
        "ab12 cd34",
        Some(&proof),
    );
    let keyex = wire::keyex_input(
        "/rooms/r1",
        "alice",
        "bob",
        1_765_400_000_000,
        "ab12 cd34",
        "AAAA",
        "BBBB",
    );
    let aad = wire::envelope_aad("/rooms/r1/msg", "alice");
    let sealed_aad = wire::keyex_aad("/rooms/r1", "alice", "bob");
    let ct = wire::encrypt_aad_with_iv(&f.aes_key, b"hello", &aad, &f.iv).unwrap();
    serde_json::json!({
        "identityJwk": wire::signing_key_to_jwk(&f.identity).unwrap(),
        "identityFingerprint": primitives::fingerprint_jwk(&wire::public_jwk(
            &wire::signing_key_to_jwk(&f.identity).unwrap()
        )),
        "announceInput": String::from_utf8(announce).unwrap(),
        "passwordHash": "hunter2",
        "proof": proof,
        "signedAnnounceInput": String::from_utf8(signed.clone()).unwrap(),
        "keyexInput": String::from_utf8(keyex).unwrap(),
        "envelopeAad": String::from_utf8(aad).unwrap(),
        "sealedKeyAad": String::from_utf8(sealed_aad).unwrap(),
        "aesKey": B64.encode(&f.aes_key),
        "iv": B64.encode(&f.iv),
        "plaintext": "hello",
        "ciphertext": B64.encode(ct),
        "rustSignature": B64.encode(primitives::sign(&f.identity, &signed).unwrap()),
    })
}

/// Print the vectors (run with `-- --ignored --nocapture` to regenerate;
/// `jsSignature` is then added by the JS suite's generator).
#[test]
#[ignore]
fn print_vectors() {
    println!("{}", serde_json::to_string_pretty(&computed()).unwrap());
}

#[test]
fn rust_builds_the_shared_bytes() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let ours = computed();
    for (key, value) in ours.as_object().unwrap() {
        assert_eq!(&file[key], value, "{key}");
    }
}

#[test]
fn rust_accepts_the_js_signature() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let public = primitives::jwk_to_public_key(&file["identityJwk"]).unwrap();
    let signed = file["signedAnnounceInput"].as_str().unwrap().as_bytes();
    let js = B64.decode(file["jsSignature"].as_str().unwrap()).unwrap();
    assert!(primitives::verify(&public, signed, &js).unwrap());
    let mut forged = signed.to_vec();
    forged[0] ^= 1;
    assert!(!primitives::verify(&public, &forged, &js).unwrap());
}

#[test]
fn a_moved_ciphertext_does_not_decrypt() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let key = B64.decode(file["aesKey"].as_str().unwrap()).unwrap();
    let iv = B64.decode(file["iv"].as_str().unwrap()).unwrap();
    let ct = B64.decode(file["ciphertext"].as_str().unwrap()).unwrap();
    let aad = wire::envelope_aad("/rooms/r1/msg", "alice");
    assert_eq!(wire::decrypt_aad(&key, &ct, &iv, &aad).unwrap(), b"hello");
    for (address, from) in [("/rooms/r2/msg", "alice"), ("/rooms/r1/msg", "mallory")] {
        let aad = wire::envelope_aad(address, from);
        assert!(wire::decrypt_aad(&key, &ct, &iv, &aad).is_err());
    }
}

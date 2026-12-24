//! Wire compatibility: a token that uses none of the newer fields must sign
//! the same bytes as before they existed. The expected payloads below were
//! produced by clasp-caps 4.5.0 for the same token contents.

use clasp_caps::{CapabilityToken, ProofLink};
use ed25519_dalek::SigningKey;

const ROOT: &str = concat!(
    "87a776657273696f6e01a6697373756572dc0020cc8acc88cce3ccdd7409ccf1cc95ccfd52ccdb2d",
    "3cccba5d72ccca6709ccbf1dcc94121bccf374cc8801ccb40f6f5ca861756469656e6365c0a67363",
    "6f70657392b077726974653a2f6c69676874732f2a2aa8726561643a2f2a2aaa657870697265735f",
    "6174ce713fb300a56e6f6e6365d92430303030303030302d303030302d343030302d383030302d30",
    "3030303030303030303031a670726f6f667390",
);

const ROOT_WITH_AUDIENCE: &str = concat!(
    "87a776657273696f6e01a6697373756572dc0020cc8acc88cce3ccdd7409ccf1cc95ccfd52ccdb2d",
    "3cccba5d72ccca6709ccbf1dcc94121bccf374cc8801ccb40f6f5ca861756469656e6365dc0020cc",
    "8139770ecca87d175f56cca35466ccc34c7ecccccccbcc8dcc8acc91ccb4ccee37cca25dccf60f5b",
    "cc8fccc9ccb3cc94a673636f70657392b077726974653a2f6c69676874732f2a2aa8726561643a2f",
    "2a2aaa657870697265735f6174ce713fb300a56e6f6e6365d92430303030303030302d303030302d",
    "343030302d383030302d303030303030303030303031a670726f6f667390",
);

const CHILD_WITH_OLD_LINK: &str = concat!(
    "87a776657273696f6e01a6697373756572dc0020cc8139770ecca87d175f56cca35466ccc34c7ecc",
    "cccccbcc8dcc8acc91ccb4ccee37cca25dccf60f5bcc8fccc9ccb3cc94a861756469656e6365c0a6",
    "73636f70657391b277726974653a2f6c69676874732f612f2a2aaa657870697265735f6174ce713f",
    "b300a56e6f6e6365d92430303030303030302d303030302d343030302d383030302d303030303030",
    "303030303032a670726f6f66739183a6697373756572dc0020cc8acc88cce3ccdd7409ccf1cc95cc",
    "fd52ccdb2d3cccba5d72ccca6709ccbf1dcc94121bccf374cc8801ccb40f6f5ca673636f70657392",
    "b077726974653a2f6c69676874732f2a2aa8726561643a2f2a2aa97369676e6174757265c4400707",
    "07070707070707070707070707070707070707070707070707070707070707070707070707070707",
    "07070707070707070707070707070707070707070707",
);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn public(seed: u8) -> Vec<u8> {
    SigningKey::from_bytes(&[seed; 32])
        .verifying_key()
        .to_bytes()
        .to_vec()
}

fn root() -> CapabilityToken {
    CapabilityToken {
        version: 1,
        issuer: public(1),
        audience: None,
        scopes: vec!["write:/lights/**".to_string(), "read:/**".to_string()],
        expires_at: 1_900_000_000,
        nonce: "00000000-0000-4000-8000-000000000001".to_string(),
        proofs: vec![],
        signature: vec![],
        subject: None,
    }
}

#[test]
fn a_root_token_signs_the_same_bytes_as_before() {
    assert_eq!(hex(&root().signable_payload().unwrap()), ROOT);
}

#[test]
fn a_root_token_with_an_audience_signs_the_same_bytes_as_before() {
    let token = CapabilityToken {
        audience: Some(public(2)),
        ..root()
    };
    assert_eq!(hex(&token.signable_payload().unwrap()), ROOT_WITH_AUDIENCE);
}

#[test]
fn a_token_with_an_old_proof_link_signs_the_same_bytes_as_before() {
    let parent = root();
    let child = CapabilityToken {
        issuer: public(2),
        scopes: vec!["write:/lights/a/**".to_string()],
        nonce: "00000000-0000-4000-8000-000000000002".to_string(),
        proofs: vec![ProofLink {
            issuer: parent.issuer.clone(),
            scopes: parent.scopes.clone(),
            signature: vec![7u8; 64],
            audience: None,
            expires_at: None,
            nonce: None,
            subject: None,
        }],
        ..root()
    };
    assert_eq!(hex(&child.signable_payload().unwrap()), CHILD_WITH_OLD_LINK);
}

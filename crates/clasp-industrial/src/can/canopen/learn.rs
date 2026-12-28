//! What the gateway reads of a node before its points: the PDOs it
//! sends and what they carry, and how often it sends its heartbeat.

use std::time::Duration;

use super::super::link::Frame;
use super::client::{Client, Fail};
use super::pdo::{Tpdo, COMMUNICATION, MAPPING};

/// The most TPDOs read of a node. CiA 301's predefined set has four; a
/// node with more says which in its EDS, and few have over eight.
pub const MOST_TPDOS: u16 = 8;

fn u32_of(bytes: &[u8]) -> u32 {
    let mut word = [0u8; 4];
    let n = bytes.len().min(4);
    word[..n].copy_from_slice(&bytes[..n]);
    u32::from_le_bytes(word)
}

/// The TPDOs `node` has in use.
pub async fn tpdos(
    client: &mut Client,
    node: u8,
    side: &mut Vec<Frame>,
) -> Result<Vec<Tpdo>, Fail> {
    let mut out = Vec::new();
    for n in 0..MOST_TPDOS {
        let cob_id = match client.upload(node, COMMUNICATION + n, 1, side).await {
            Ok(bytes) => u32_of(&bytes),
            Err(Fail::Missing(_)) => break,
            Err(Fail::Refused(_)) => continue,
            Err(e) => return Err(e),
        };
        if cob_id & 0x8000_0000 != 0 {
            continue;
        }
        let count = match client.upload(node, MAPPING + n, 0, side).await {
            Ok(bytes) => bytes.first().copied().unwrap_or(0),
            Err(Fail::Missing(_) | Fail::Refused(_)) => continue,
            Err(e) => return Err(e),
        };
        if count == 0 || count > 64 {
            continue;
        }
        let mut entries = Vec::with_capacity(usize::from(count));
        for sub in 1..=count {
            match client.upload(node, MAPPING + n, sub, side).await {
                Ok(bytes) => entries.push(u32_of(&bytes)),
                Err(Fail::Missing(_) | Fail::Refused(_)) => break,
                Err(e) => return Err(e),
            }
        }
        if entries.len() != usize::from(count) {
            continue;
        }
        if let Some(tpdo) = Tpdo::from_parameters(cob_id, &entries) {
            out.push(tpdo);
        }
    }
    Ok(out)
}

/// How often `node` sends its heartbeat (object 1017); none when it
/// sends none or does not say.
pub async fn heartbeat(
    client: &mut Client,
    node: u8,
    side: &mut Vec<Frame>,
) -> Result<Option<Duration>, Fail> {
    match client.upload(node, 0x1017, 0, side).await {
        Ok(bytes) => {
            let ms = u32_of(&bytes) & 0xFFFF;
            Ok((ms > 0).then(|| Duration::from_millis(u64::from(ms))))
        }
        Err(Fail::Missing(_) | Fail::Refused(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

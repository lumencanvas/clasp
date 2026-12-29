use std::time::{Duration, Instant};

use crate::*;

/// A chunk laid out by hand from Tables 154, 158 and 159: publisher 0x1234
/// (UInt16), writer 42, bytes 4 to 7 of a 10 byte data set message with
/// sequence number 7.
const LAID_OUT: [u8; 23] = [
    0xD1, // version 1, publisher id, payload header, extended flags 1
    0x81, // a UInt16 publisher id, extended flags 2
    0x01, // a chunk of a data set message
    0x34, 0x12, // publisher
    0x2A, 0x00, // the payload header: the writer id alone
    0x07, 0x00, // sequence number
    0x04, 0x00, 0x00, 0x00, // offset
    0x0A, 0x00, 0x00, 0x00, // total size
    0x03, 0x00, 0x00, 0x00, 0x01, 0x02, // data, a byte string (cut short below)
];

#[test]
fn a_chunk_reads_and_writes_as_laid_out() {
    let mut bytes = LAID_OUT.to_vec();
    bytes.push(0x03);
    let message = NetworkMessage::decode(&bytes).unwrap();
    assert_eq!(message.publisher_id, Some(PublisherId::UInt16(0x1234)));
    assert!(message.payload_header);
    assert_eq!(
        message.body,
        Body::Chunk(Chunk {
            of: Chunked::DataSet,
            writer_id: Some(42),
            sequence: 7,
            offset: 4,
            total_size: 10,
            data: vec![1, 2, 3],
        })
    );
    assert_eq!(message.encode().unwrap(), bytes);
    // Data shorter than it says is refused.
    assert!(NetworkMessage::decode(&LAID_OUT).is_err());
}

fn press(sequence: u16) -> NetworkMessage {
    let values = (0..40)
        .map(|i| Variant::String(format!("value number {i}")))
        .collect();
    let mut set = DataSetMessage::key_frame(42, values);
    set.sequence = Some(sequence);
    let mut message = NetworkMessage::data(PublisherId::UInt16(7), 100, vec![set]);
    if let Some(g) = &mut message.group {
        g.sequence_number = Some(500);
    }
    message
}

#[test]
fn a_split_message_comes_back_in_any_order_and_once() {
    let message = press(9);
    let chunks = message.split(200).unwrap();
    assert!(chunks.len() > 3, "{} chunks", chunks.len());
    for (i, c) in chunks.iter().enumerate() {
        assert!(c.encode().unwrap().len() <= 200);
        assert_eq!(c.group.unwrap().sequence_number, Some(500 + i as u16));
        let Body::Chunk(chunk) = &c.body else {
            panic!()
        };
        assert_eq!((chunk.writer_id, chunk.sequence), (Some(42), 9));
        // Through the wire and back.
        assert_eq!(&NetworkMessage::decode(&c.encode().unwrap()).unwrap(), c);
    }
    let mut r = Reassembler::default();
    let now = Instant::now();
    let mut back = None;
    // Last first, one heard twice; the first chunk completes it.
    for c in chunks[1..].iter().rev().chain([&chunks[2], &chunks[0]]) {
        if let Some(m) = r.add(c.clone(), now).unwrap() {
            assert!(back.is_none());
            back = Some(m);
        }
    }
    assert_eq!(back, Some(message));
    assert_eq!(r.pending(), 0);
}

#[test]
fn a_message_that_fits_is_not_split_and_passes_through() {
    let message = press(1);
    assert_eq!(message.split(65535).unwrap(), vec![message.clone()]);
    let mut r = Reassembler::default();
    assert_eq!(
        r.add(message.clone(), Instant::now()).unwrap(),
        Some(message)
    );
    assert!(press(1).split(20).is_err(), "no room for data");
}

#[test]
fn publishers_and_sequence_numbers_are_kept_apart() {
    let now = Instant::now();
    let mut r = Reassembler::default();
    let a = press(9).split(200).unwrap();
    let mut b = press(9).split(200).unwrap();
    for c in &mut b {
        c.publisher_id = Some(PublisherId::UInt16(8));
    }
    let next = press(10).split(200).unwrap();
    for c in &a[1..] {
        assert_eq!(r.add(c.clone(), now).unwrap(), None);
    }
    for c in b[1..].iter().chain(&next[1..]) {
        assert_eq!(r.add(c.clone(), now).unwrap(), None);
    }
    assert_eq!(r.pending(), 3);
    assert_eq!(
        r.add(b[0].clone(), now).unwrap().unwrap().publisher_id,
        Some(PublisherId::UInt16(8))
    );
    assert_eq!(
        r.add(a[0].clone(), now).unwrap().unwrap().publisher_id,
        Some(PublisherId::UInt16(7))
    );
    assert_eq!(r.pending(), 1);
}

fn piece(offset: u32, total: u32, data: &[u8]) -> NetworkMessage {
    let mut m = press(3);
    m.payload_header = true;
    m.body = Body::Chunk(Chunk {
        of: Chunked::DataSet,
        writer_id: Some(42),
        sequence: 3,
        offset,
        total_size: total,
        data: data.to_vec(),
    });
    m
}

#[test]
fn a_piece_that_cannot_fit_is_refused_and_the_rest_kept() {
    let now = Instant::now();
    let mut r = Reassembler::default();
    assert!(r.add(piece(8, 10, &[0; 3]), now).is_err(), "past the end");
    assert!(r.add(piece(0, 0, &[]), now).is_err(), "empty");
    assert!(r.add(piece(0, 9 << 20, &[0; 3]), now).is_err(), "too large");
    assert_eq!(r.add(piece(4, 10, &[0; 3]), now).unwrap(), None);
    assert!(
        r.add(piece(6, 10, &[0; 3]), now).is_err(),
        "over the one at 4"
    );
    assert!(
        r.add(piece(2, 10, &[0; 3]), now).is_err(),
        "under the one at 4"
    );
    assert!(
        r.add(piece(4, 10, &[1; 3]), now).is_err(),
        "at 4, other bytes"
    );
    assert!(r.add(piece(0, 12, &[0; 3]), now).is_err(), "another size");
    assert_eq!(
        r.add(piece(4, 10, &[0; 3]), now).unwrap(),
        None,
        "heard twice"
    );
    assert_eq!(r.pending(), 1);
}

#[test]
fn a_message_missing_pieces_is_dropped_in_time() {
    let now = Instant::now();
    let mut r = Reassembler::default();
    assert_eq!(r.add(piece(4, 10, &[0; 3]), now).unwrap(), None);
    assert_eq!(r.expire(now + Duration::from_secs(4)), 0);
    assert_eq!(r.expire(now + Duration::from_secs(5)), 1);
    assert_eq!(r.pending(), 0);
}

#[test]
fn past_a_limit_the_oldest_is_dropped() {
    let now = Instant::now();
    let limits = Limits {
        pending: 2,
        ..Limits::default()
    };
    let mut r = Reassembler::new(limits);
    let firsts: Vec<_> = (1..=3).map(|s| press(s).split(200).unwrap()).collect();
    for chunks in &firsts {
        for c in &chunks[1..] {
            r.add(c.clone(), now).unwrap();
        }
    }
    assert_eq!(r.pending(), 2);
    // The other two complete; the first, oldest, is gone.
    assert!(r.add(firsts[1][0].clone(), now).unwrap().is_some());
    assert!(r.add(firsts[2][0].clone(), now).unwrap().is_some());
    assert_eq!(r.add(firsts[0][0].clone(), now).unwrap(), None);

    let mut r = Reassembler::new(Limits {
        bytes: 400,
        ..Limits::default()
    });
    let chunks = press(4).split(200).unwrap();
    for c in &chunks[1..] {
        r.add(c.clone(), now).unwrap();
    }
    // Too many bytes for one message: its oldest pieces went, so it
    // never completes.
    assert_eq!(r.add(chunks[0].clone(), now).unwrap(), None);

    let mut r = Reassembler::new(Limits {
        pieces: 2,
        ..Limits::default()
    });
    let chunks = press(5).split(200).unwrap();
    assert!(chunks.len() > 3);
    r.add(chunks[1].clone(), now).unwrap();
    r.add(chunks[2].clone(), now).unwrap();
    assert!(r.add(chunks[3].clone(), now).is_err(), "a third piece");
}

#[test]
fn a_metadata_announcement_is_split_and_put_back() {
    let response = NetworkMessage {
        publisher_id: Some(PublisherId::UInt16(2234)),
        body: Body::DiscoveryResponse(DiscoveryResponse::MetaData {
            sequence: 12,
            writer_id: 62541,
            metadata: Box::new(crate::tests::meta()),
            status: StatusCode::GOOD,
        }),
        ..DiscoveryRequest::metadata(vec![]).into_message()
    };
    let chunks = response.split(64).unwrap();
    assert!(chunks.len() > 2);
    for c in &chunks {
        let Body::Chunk(chunk) = &c.body else {
            panic!()
        };
        assert_eq!(
            (chunk.of, chunk.writer_id, chunk.sequence),
            (Chunked::DiscoveryResponse, None, 12)
        );
        assert!(!c.payload_header);
    }
    let mut r = Reassembler::default();
    let now = Instant::now();
    let mut back = None;
    for c in chunks {
        back = r
            .add(NetworkMessage::decode(&c.encode().unwrap()).unwrap(), now)
            .unwrap();
    }
    assert_eq!(back, Some(response));
}

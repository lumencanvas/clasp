use super::*;

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

#[test]
fn a_memory_read_is_laid_out_as_omron_documents_it() {
    // Read one word of D100, node 10 on this network to node 1's CPU.
    let mut data = Vec::new();
    address(&mut data, 0x82, 100, 0);
    data.extend_from_slice(&1u16.to_be_bytes());
    let to = Node {
        network: 0,
        node: 1,
        unit: 0,
    };
    let from = Node {
        network: 0,
        node: 10,
        unit: 0,
    };
    let frame = command(to, from, 0, MEMORY_READ, &data);
    assert_eq!(
        frame,
        hex("80 00 02 00 01 00 00 0A 00 00 01 01 82 00 64 00 00 01")
    );

    let read = parse(&frame).unwrap();
    assert!(!read.answer);
    assert_eq!((read.to, read.from, read.command), (to, from, MEMORY_READ));
    assert_eq!(read.data, hex("82 00 64 00 00 01"));
}

#[test]
fn an_answer_swaps_the_nodes_and_carries_an_end_code() {
    let asked = parse(&hex(
        "80 00 02 00 01 00 00 0A 00 07 01 01 82 00 64 00 00 01",
    ))
    .unwrap();
    let back = answer(&asked, 0, &[0x12, 0x34]);
    assert_eq!(back, hex("C0 00 02 00 0A 00 00 01 00 07 01 01 00 00 12 34"));
    let read = parse(&back).unwrap();
    assert!(read.answer);
    assert_eq!((read.sid, read.end, read.data), (7, 0, vec![0x12, 0x34]));
}

#[test]
fn the_flag_bits_of_an_end_code_are_left_out() {
    // 0x0040 is a normal end from a CPU with a fatal error, 0x8000 one that
    // passed a relay error; 0x1103 with both is still past the end.
    for (code, end) in [("00 40", 0), ("80 00", 0), ("91 C3", 0x1103)] {
        let frame = hex(&format!("C0 00 02 00 0A 00 00 01 00 07 01 01 {code}"));
        assert_eq!(parse(&frame).unwrap().end, end, "{code}");
    }
}

#[test]
fn short_frames_are_refused() {
    assert!(parse(&hex("C0 00 02 00 0A")).is_err());
    assert!(parse(&hex("C0 00 02 00 0A 00 00 01 00 07 01 01")).is_err());
}

#[test]
fn fins_tcp_asks_for_a_node_number() {
    let asked = tcp(TCP_NODE_REQUEST, &[0, 0, 0, 0]);
    assert_eq!(
        asked,
        hex("46 49 4E 53 00 00 00 0C 00 00 00 00 00 00 00 00 00 00 00 00")
    );
    let head: [u8; TCP_HEADER_LEN] = asked[..TCP_HEADER_LEN].try_into().unwrap();
    assert_eq!(tcp_header(&head).unwrap(), (4, TCP_NODE_REQUEST, 0));
    let mut bad = head;
    bad[0] = b'X';
    assert!(tcp_header(&bad).is_err());
}

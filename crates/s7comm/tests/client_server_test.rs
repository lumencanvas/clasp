//! The client against the PLC in memory, over TCP.

use std::time::Duration;

use s7comm::server::{Memory, Server};
use s7comm::{Area, Client, Error, ItemError, Options, Read, Write};

async fn plc(server: impl FnOnce(Server) -> Server) -> (Memory, std::net::SocketAddr) {
    let memory = Memory::new();
    memory.add_db(1, 4000);
    let s = Server::bind("127.0.0.1:0", memory.clone()).await.unwrap();
    let s = server(s);
    let addr = s.local_addr().unwrap();
    tokio::spawn(s.run());
    (memory, addr)
}

fn options() -> Options {
    Options::rack_slot(0, 1).timeout(Duration::from_secs(2))
}

#[tokio::test]
async fn reads_and_writes_bytes_and_bits() {
    let (memory, addr) = plc(|s| s).await;
    let mut client = Client::connect(addr, options()).await.unwrap();
    assert_eq!(client.pdu_size(), 480, "the PLC's most");

    memory
        .write(Area::DataBlock(1), 4, &21.5f32.to_be_bytes())
        .unwrap();
    let speed = client.read_area(Area::DataBlock(1), 4, 4).await.unwrap();
    assert_eq!(f32::from_be_bytes(speed.try_into().unwrap()), 21.5);

    client
        .write_area(Area::Flags, 10, &[0x12, 0x34])
        .await
        .unwrap();
    assert_eq!(memory.read(Area::Flags, 10, 2).unwrap(), [0x12, 0x34]);

    // A bit is written alone: the rest of its byte stays.
    client.write_bit(Area::Flags, 10, 0, true).await.unwrap();
    assert_eq!(memory.read(Area::Flags, 10, 1).unwrap(), [0x13]);
    assert!(client.read_bit(Area::Flags, 10, 4).await.unwrap());
    assert!(!client.read_bit(Area::Flags, 10, 3).await.unwrap());

    memory.write(Area::Timers, 3, &[0x21, 0x50]).unwrap();
    assert_eq!(
        client.read_area(Area::Timers, 3, 1).await.unwrap(),
        [0x21, 0x50]
    );
    client
        .write_area(Area::Counters, 7, &[0, 42])
        .await
        .unwrap();
    assert_eq!(memory.read(Area::Counters, 7, 1).unwrap(), [0, 42]);
}

#[tokio::test]
async fn a_read_bigger_than_the_pdu_and_many_items_take_several_requests() {
    let (memory, addr) = plc(|s| s.pdu_size(240)).await;
    let mut client = Client::connect(addr, options()).await.unwrap();
    assert_eq!(client.pdu_size(), 240);
    let pattern: Vec<u8> = (0..4000u32).map(|i| (i % 251) as u8).collect();
    memory.write(Area::DataBlock(1), 0, &pattern).unwrap();
    assert_eq!(
        client.read_area(Area::DataBlock(1), 0, 4000).await.unwrap(),
        pattern
    );
    let reads: Vec<Read> = (0..50)
        .map(|i| Read {
            area: Area::DataBlock(1),
            start: i * 7,
            len: 3,
        })
        .collect();
    let answers = client.read(&reads).await.unwrap();
    for (i, answer) in answers.into_iter().enumerate() {
        let at = i * 7;
        assert_eq!(answer.unwrap(), pattern[at..at + 3], "item {i}");
    }
    let big: Vec<u8> = pattern.iter().rev().copied().collect();
    client
        .write_area(Area::DataBlock(1), 0, &big)
        .await
        .unwrap();
    assert_eq!(memory.read(Area::DataBlock(1), 0, 4000).unwrap(), big);
}

#[tokio::test]
async fn an_item_refused_fails_alone() {
    let (_memory, addr) = plc(|s| s).await;
    let mut client = Client::connect(addr, options()).await.unwrap();
    let answers = client
        .read(&[
            Read {
                area: Area::DataBlock(1),
                start: 0,
                len: 2,
            },
            Read {
                area: Area::DataBlock(9),
                start: 0,
                len: 2,
            },
            Read {
                area: Area::DataBlock(1),
                start: 3999,
                len: 2,
            },
        ])
        .await
        .unwrap();
    assert_eq!(answers[0], Ok(vec![0, 0]));
    assert_eq!(
        answers[1].as_ref().unwrap_err().code,
        ItemError::NO_SUCH_OBJECT
    );
    assert_eq!(
        answers[2].as_ref().unwrap_err().code,
        ItemError::OUT_OF_RANGE
    );
    let written = client
        .write(&[
            Write::Bytes {
                area: Area::DataBlock(1),
                start: 0,
                data: &[1],
            },
            Write::Bit {
                area: Area::DataBlock(2),
                byte: 0,
                bit: 1,
                value: true,
            },
        ])
        .await
        .unwrap();
    assert_eq!(written[0], Ok(()));
    assert_eq!(written[1].unwrap_err().code, ItemError::NO_SUCH_OBJECT);
    let err = client
        .read_area(Area::DataBlock(9), 0, 1)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("does not exist"), "{err}");
    // The connection goes on.
    assert_eq!(
        client.read_area(Area::DataBlock(1), 0, 1).await.unwrap(),
        [1]
    );
}

#[tokio::test]
async fn put_get_not_permitted_refuses_every_request_and_says_where_to_permit_it() {
    let (_memory, addr) = plc(|s| s.put_get(false)).await;
    let mut client = Client::connect(addr, options()).await.unwrap();
    let err = client.read_area(Area::Flags, 0, 1).await.unwrap_err();
    assert!(
        matches!(err, Error::Rejected(e) if e.number() == 0x8104),
        "{err:?}"
    );
    assert!(err.to_string().contains("PUT/GET"), "{err}");
    // Refused, not broken.
    assert!(client.read_area(Area::Flags, 0, 1).await.is_err());
    assert!(!matches!(
        client.read_area(Area::Flags, 0, 1).await,
        Err(Error::Closed)
    ));
}

#[tokio::test]
async fn the_wrong_slot_is_refused_with_a_hint() {
    let (_memory, addr) = plc(|s| s.rack_slot(0, 2)).await;
    let err = Client::connect(addr, options()).await.err().unwrap();
    assert!(matches!(err, Error::Refused(_)), "{err:?}");
    assert!(err.to_string().contains("slot 2 for an S7-300"), "{err}");
    assert!(Client::connect(addr, Options::rack_slot(0, 2))
        .await
        .is_ok());
}

#[tokio::test]
async fn a_plc_that_never_answers_times_out_and_the_connection_is_done() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _held = listener.accept().await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let quick = Options::rack_slot(0, 1).timeout(Duration::from_millis(200));
    let err = Client::connect(addr, quick).await.err().unwrap();
    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
}

#[tokio::test]
async fn requests_no_item_can_name_are_refused_before_sending() {
    let (_memory, addr) = plc(|s| s).await;
    let mut client = Client::connect(addr, options()).await.unwrap();
    assert!(matches!(
        client.read_area(Area::Flags, 0, 0).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        client.write_bit(Area::Flags, 0, 8, true).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        client.write_area(Area::Timers, 0, &[1]).await,
        Err(Error::Invalid(_))
    ));
    assert!(client.read_area(Area::Flags, 0, 1).await.is_ok());
}

#[tokio::test]
async fn peripheral_inputs_are_read_and_peripheral_outputs_written() {
    let (memory, addr) = plc(|s| s).await;
    let mut client = Client::connect(addr, options()).await.unwrap();
    memory.write(Area::Inputs, 256, &[0x0F, 0xA0]).unwrap();
    assert_eq!(
        client
            .read_area(Area::PeripheralInputs, 256, 2)
            .await
            .unwrap(),
        [0x0F, 0xA0]
    );
    client
        .write_area(Area::PeripheralOutputs, 256, &[1, 2])
        .await
        .unwrap();
    assert_eq!(memory.read(Area::Outputs, 256, 2).unwrap(), [1, 2]);
    assert!(matches!(
        client.read_area(Area::PeripheralOutputs, 256, 2).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        client.write_area(Area::PeripheralInputs, 256, &[1]).await,
        Err(Error::Invalid(_))
    ));
}

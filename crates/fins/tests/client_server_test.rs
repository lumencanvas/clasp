//! The client against the PLC in memory, over FINS/UDP and FINS/TCP.

use std::time::Duration;

use fins::server::Server;
use fins::{Area, Client, Error, Options, Transport};

fn options(transport: Transport) -> Options {
    Options {
        transport,
        timeout: Duration::from_millis(500),
        ..Options::default()
    }
}

async fn both() -> (Server, Vec<Client>) {
    let plc = Server::bind("127.0.0.1:0").await.unwrap();
    let mut clients = Vec::new();
    for transport in [Transport::Udp, Transport::Tcp] {
        clients.push(
            Client::connect(plc.local_addr(), options(transport))
                .await
                .unwrap(),
        );
    }
    (plc, clients)
}

#[tokio::test]
async fn words_go_both_ways() {
    let (plc, clients) = both().await;
    for mut c in clients {
        plc.set_words(Area::Dm, 100, &[1, 2, 3]);
        assert_eq!(c.read_words(Area::Dm, 100, 3).await.unwrap(), [1, 2, 3]);
        c.write_words(Area::Holding, 5, &[0xBEEF]).await.unwrap();
        assert_eq!(plc.words(Area::Holding, 5, 1), [0xBEEF]);
        c.write_words(Area::Em(2), 0, &[7]).await.unwrap();
        assert_eq!(plc.words(Area::Em(2), 0, 1), [7]);
        assert_eq!(plc.words(Area::Em(3), 0, 1), [0], "banks are apart");
        // Timers and counters share a code, counters past 0x8000.
        plc.set_words(Area::Timer, 5, &[50]);
        plc.set_words(Area::Counter, 5, &[60]);
        assert_eq!(c.read_words(Area::Timer, 5, 1).await.unwrap(), [50]);
        assert_eq!(c.read_words(Area::Counter, 5, 1).await.unwrap(), [60]);
    }
}

#[tokio::test]
async fn long_reads_go_in_pieces() {
    let (plc, clients) = both().await;
    let words: Vec<u16> = (0..2500).collect();
    plc.set_words(Area::Dm, 0, &words);
    for mut c in clients {
        assert_eq!(c.read_words(Area::Dm, 0, 2500).await.unwrap(), words);
        c.write_words(Area::Dm, 5000, &words).await.unwrap();
        assert_eq!(plc.words(Area::Dm, 5000, 2500), words);
    }
}

#[tokio::test]
async fn bits_are_bits_of_words_and_flags() {
    let (plc, clients) = both().await;
    for mut c in clients {
        plc.set_words(Area::Work, 10, &[0, 0]);
        c.write_bits(Area::Work, 10, 14, &[true, true, true])
            .await
            .unwrap();
        assert_eq!(plc.words(Area::Work, 10, 2), [0xC000, 0x0001]);
        assert_eq!(
            c.read_bits(Area::Work, 10, 13, 5).await.unwrap(),
            [false, true, true, true, false]
        );
        plc.set_bits(Area::Counter, 3, 0, &[true]);
        assert_eq!(
            c.read_bits(Area::Counter, 2, 0, 3).await.unwrap(),
            [false, true, false]
        );
        assert_eq!(c.read_bits(Area::Timer, 3, 0, 1).await.unwrap(), [false]);
        let e = c.write_bits(Area::Timer, 3, 0, &[true]).await.unwrap_err();
        assert_eq!(e.end_code(), Some(0x2101), "{e}");
    }
}

#[tokio::test]
async fn refusals_carry_the_end_code_and_leave_the_link_up() {
    let (_plc, clients) = both().await;
    for mut c in clients {
        let e = c.read_words(Area::Dm, 32767, 2).await.unwrap_err();
        assert_eq!(e.end_code(), Some(0x1104), "{e}");
        let e = c.write_words(Area::Auxiliary, 100, &[1]).await.unwrap_err();
        assert_eq!(e.end_code(), Some(0x2101), "{e}");
        assert!(c.read_bits(Area::EmCurrent, 0, 0, 1).await.is_err());
        // Still answering.
        c.read_words(Area::Dm, 0, 1).await.unwrap();
    }
}

#[tokio::test]
async fn the_controller_says_what_it_is() {
    let (plc, clients) = both().await;
    plc.set_model("CP1L-EM40DT", "01.10");
    for mut c in clients {
        let cpu = c.controller().await.unwrap();
        assert_eq!(
            (cpu.model.as_str(), cpu.version.as_str()),
            ("CP1L-EM40DT", "01.10")
        );
    }
}

#[tokio::test]
async fn fins_tcp_hands_out_node_numbers() {
    let plc = Server::bind("127.0.0.1:0").await.unwrap();
    let a = Client::connect(plc.local_addr(), options(Transport::Tcp))
        .await
        .unwrap();
    let b = Client::connect(plc.local_addr(), options(Transport::Tcp))
        .await
        .unwrap();
    assert_eq!(a.nodes().0.node, fins::server::NODE);
    assert_ne!(a.nodes().1.node, b.nodes().1.node);
}

#[tokio::test]
async fn a_udp_frame_to_another_node_goes_unanswered() {
    let plc = Server::bind("127.0.0.1:0").await.unwrap();
    plc.set_node(9);
    let mut c = Client::connect(plc.local_addr(), options(Transport::Udp))
        .await
        .unwrap();
    let e = c.read_words(Area::Dm, 0, 1).await.unwrap_err();
    assert!(matches!(e, Error::Timeout(_)), "{e}");
    assert!(matches!(
        c.read_words(Area::Dm, 0, 1).await,
        Err(Error::Closed)
    ));
    let mut c = Client::connect(
        plc.local_addr(),
        Options {
            node: Some(9),
            ..options(Transport::Udp)
        },
    )
    .await
    .unwrap();
    c.read_words(Area::Dm, 0, 1).await.unwrap();
}

#[tokio::test]
async fn a_dropped_plc_fails_the_next_request() {
    let plc = Server::bind("127.0.0.1:0").await.unwrap();
    let mut c = Client::connect(plc.local_addr(), options(Transport::Tcp))
        .await
        .unwrap();
    c.read_words(Area::Dm, 0, 1).await.unwrap();
    drop(plc);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(c.read_words(Area::Dm, 0, 1).await.is_err());
}

//! The client against the PLC in memory, in every frame, code and
//! transport.

use std::time::Duration;

use melsec::server::Server;
use melsec::{Client, Code, Device, Error, Frame, Options, Series, Transport};

fn every_way() -> Vec<Options> {
    let mut out = Vec::new();
    for transport in [Transport::Tcp, Transport::Udp] {
        for frame in [Frame::E3, Frame::E4] {
            for code in [Code::Binary, Code::Ascii] {
                out.push(Options {
                    transport,
                    frame,
                    code,
                    timeout: Duration::from_secs(2),
                    ..Options::default()
                });
            }
        }
    }
    out
}

#[tokio::test]
async fn words_and_bits_both_ways_in_every_frame_and_code() {
    let plc = Server::bind("127.0.0.1:0", Series::Q).await.unwrap();
    for options in every_way() {
        let way = format!("{options:?}");
        let mut c = Client::connect(plc.local_addr(), options).await.unwrap();
        plc.set_words(Device::D, 100, &[1, 0xBEEF, 3]);
        assert_eq!(
            c.read_words(Device::D, 100, 3).await.unwrap(),
            [1, 0xBEEF, 3],
            "{way}"
        );
        c.write_words(Device::W, 0x1A, &[0x1234]).await.unwrap();
        assert_eq!(plc.words(Device::W, 0x1A, 1), [0x1234], "{way}");
        plc.set_bits(Device::M, 7, &[true, false, true]);
        assert_eq!(
            c.read_bits(Device::M, 7, 3).await.unwrap(),
            [true, false, true],
            "{way}"
        );
        c.write_bits(Device::Y, 0x10, &[false, true, true])
            .await
            .unwrap();
        assert_eq!(plc.bits(Device::Y, 0x10, 3), [false, true, true], "{way}");
        // A bit device read as words: sixteen points each, the lowest first.
        assert_eq!(
            c.read_words(Device::M, 0, 1).await.unwrap(),
            [0b0010_1000_0000],
            "{way}"
        );
        let (name, _) = c.type_name().await.unwrap();
        assert_eq!(name, "Q03UDVCPU", "{way}");
    }
}

#[tokio::test]
async fn long_reads_go_in_several_requests() {
    let plc = Server::bind("127.0.0.1:0", Series::Q).await.unwrap();
    let words: Vec<u16> = (0..2000).collect();
    let mut c = Client::connect(plc.local_addr(), Options::default())
        .await
        .unwrap();
    c.write_words(Device::D, 0, &words).await.unwrap();
    assert_eq!(c.read_words(Device::D, 0, 2000).await.unwrap(), words);
    let bits: Vec<bool> = (0..8000).map(|i| i % 3 == 0).collect();
    c.write_bits(Device::M, 0, &bits).await.unwrap();
    assert_eq!(c.read_bits(Device::M, 0, 8000).await.unwrap(), bits);
}

#[tokio::test]
async fn a_refused_request_says_why_and_the_connection_goes_on() {
    let plc = Server::bind("127.0.0.1:0", Series::Q).await.unwrap();
    let mut c = Client::connect(plc.local_addr(), Options::default())
        .await
        .unwrap();
    let e = c.read_words(Device::D, 65_530, 10).await.unwrap_err();
    assert_eq!(e.end_code(), Some(0xC056), "{e}");
    assert!(e.to_string().contains("last point"));
    assert!(c.read_words(Device::D, 0, 1).await.is_ok());
    assert!(matches!(
        c.read_bits(Device::D, 0, 1).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        c.read_words(Device::RD, 0, 1).await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn the_iq_r_form_and_iq_f_numbering() {
    let plc = Server::bind("127.0.0.1:0", Series::IqF).await.unwrap();
    for code in [Code::Binary, Code::Ascii] {
        let iqr = Options {
            series: Series::IqR,
            code,
            ..Options::default()
        };
        let mut c = Client::connect(plc.local_addr(), iqr).await.unwrap();
        c.write_words(Device::RD, 5, &[42]).await.unwrap();
        assert_eq!(plc.words(Device::RD, 5, 1), [42]);
        // X17 on an iQ-F is point 15.
        let iqf = Options {
            series: Series::IqF,
            code,
            ..Options::default()
        };
        let mut c = Client::connect(plc.local_addr(), iqf).await.unwrap();
        c.write_bits(Device::X, 0o17, &[true]).await.unwrap();
        assert_eq!(plc.bits(Device::X, 15, 1), [true]);
    }
}

#[tokio::test]
async fn a_plc_in_the_other_code_does_not_answer() {
    // A real PLC drops a request in the code it is not set for; here the
    // listener is a plain socket that never answers.
    let quiet = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = quiet.local_addr().unwrap();
    let _hold = tokio::spawn(async move {
        let _conn = quiet.accept().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let options = Options {
        timeout: Duration::from_millis(300),
        ..Options::default()
    };
    let mut c = Client::connect(addr, options).await.unwrap();
    let e = c.read_words(Device::D, 0, 1).await.unwrap_err();
    assert!(matches!(e, Error::Timeout(_)));
    assert!(e.to_string().contains("binary or ASCII"));
    assert!(matches!(
        c.read_words(Device::D, 0, 1).await,
        Err(Error::Closed)
    ));
}

//! MQTT over TLS: MQTT clients send their token as the password, so a
//! listener with a certificate must speak only TLS.

#![cfg(feature = "mqtts")]

use std::sync::Arc;
use std::time::Duration;

use clasp_router::adapters::{MqttServerConfig, TlsConfig};
use clasp_router::{MultiProtocolConfig, Router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

/// MQTT 3.1.1 CONNECT, client id "t", clean session, no login.
const CONNECT: [u8; 15] = [
    0x10, 13, 0, 4, b'M', b'Q', b'T', b'T', 4, 0x02, 0, 60, 0, 1, b't',
];
const CONNACK_OK: [u8; 4] = [0x20, 2, 0, 0];

struct Listener {
    port: u16,
    cert: CertificateDer<'static>,
    _dir: tempdir::Dir,
}

mod tempdir {
    pub struct Dir(pub std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

async fn tls_listener() -> Listener {
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mqtts-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, generated.cert.pem()).unwrap();
    std::fs::write(&key_path, generated.key_pair.serialize_pem()).unwrap();

    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let config = MultiProtocolConfig {
        mqtt: Some(MqttServerConfig {
            bind_addr: format!("127.0.0.1:{port}"),
            tls: Some(TlsConfig {
                cert_path: cert_path.to_string_lossy().into_owned(),
                key_path: key_path.to_string_lossy().into_owned(),
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    tokio::spawn(async move { Router::default().serve_all(config).await });
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Listener {
        port,
        cert: generated.cert.der().clone(),
        _dir: tempdir::Dir(dir),
    }
}

#[tokio::test]
async fn a_tls_client_gets_connack() {
    let listener = tls_listener().await;
    let mut roots = RootCertStore::empty();
    roots.add(listener.cert.clone()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", listener.port))
        .await
        .unwrap();
    let mut tls = TlsConnector::from(Arc::new(client))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    tls.write_all(&CONNECT).await.unwrap();
    let mut connack = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), tls.read_exact(&mut connack))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(connack, CONNACK_OK);
    // Post-quantum key exchange, which the ring provider did not have.
    let group = tls.get_ref().1.negotiated_key_exchange_group().unwrap();
    assert_eq!(group.name(), rustls::NamedGroup::X25519MLKEM768);
}

#[tokio::test]
async fn a_plaintext_client_gets_nothing() {
    let listener = tls_listener().await;
    let mut tcp = TcpStream::connect(("127.0.0.1", listener.port))
        .await
        .unwrap();
    tcp.write_all(&CONNECT).await.unwrap();
    let mut buf = [0u8; 4];
    let read = tokio::time::timeout(Duration::from_secs(5), tcp.read(&mut buf))
        .await
        .unwrap();
    // The handshake fails: the server closes (or answers with a TLS
    // alert), never with an MQTT CONNACK.
    if let Ok(n) = read {
        assert!(n == 0 || buf[0] != CONNACK_OK[0], "got {:?}", &buf[..n]);
    }
}

use super::*;

fn identity() -> (String, String) {
    let signed = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    (signed.cert.pem(), signed.key_pair.serialize_pem())
}

fn write(dir: &std::path::Path, (cert, key): &(String, String)) -> (PathBuf, PathBuf) {
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, cert).unwrap();
    std::fs::write(&key_path, key).unwrap();
    (cert_path, key_path)
}

fn relay(cert: PathBuf, key: PathBuf) -> RelayConfig {
    RelayConfig {
        cert: Some(cert),
        key: Some(key),
        ws_tls: true,
        ..Default::default()
    }
}

fn served(files: &CertFiles) -> Vec<u8> {
    files.current.read().unwrap().cert[0].to_vec()
}

#[test]
fn builds_from_pem_files_with_tickets_and_http_1_1() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = write(dir.path(), &identity());
    let (server, _) = server_config(&relay(cert, key)).unwrap();
    assert!(server.ticketer.enabled());
    assert_eq!(server.alpn_protocols, vec![b"http/1.1".to_vec()]);
}

#[test]
fn refuses_missing_swapped_or_mismatched_files() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = write(dir.path(), &identity());
    let missing = RelayConfig {
        cert: Some(cert.clone()),
        ws_tls: true,
        ..Default::default()
    };
    assert!(server_config(&missing).is_err());
    assert!(server_config(&relay(key.clone(), cert.clone())).is_err());

    let other = identity();
    std::fs::write(&key, &other.1).unwrap();
    let mismatched = server_config(&relay(cert, key)).err().unwrap();
    assert!(
        format!("{mismatched:#}").contains("usable TLS identity"),
        "{mismatched:#}"
    );
}

#[test]
fn a_renewed_certificate_is_loaded_and_a_broken_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = write(dir.path(), &identity());
    let (_, files) = server_config(&relay(cert.clone(), key.clone())).unwrap();
    let first = served(&files);
    assert!(!files.reload_if_changed().unwrap(), "nothing changed");

    let renewed = identity();
    write(dir.path(), &renewed);
    assert!(files.reload_if_changed().unwrap());
    let second = served(&files);
    assert_ne!(first, second, "the renewed certificate is served");

    // Half a renewal: a new certificate with the old key.
    std::fs::write(&cert, identity().0).unwrap();
    assert!(files.reload_if_changed().is_err());
    assert_eq!(served(&files), second, "the certificate in use is kept");
    // The key arrives: the next check loads the pair.
    std::fs::write(&cert, &renewed.0).unwrap();
    std::fs::write(&key, &renewed.1).unwrap();
    let third = identity();
    write(dir.path(), &third);
    assert!(files.reload_if_changed().unwrap());
    assert_ne!(served(&files), second);
}

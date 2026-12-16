use super::nats_url_credentials;
use clap::Parser;

#[test]
fn nats_url_credentials_are_read_and_decoded() {
    assert_eq!(nats_url_credentials("nats://nats:4222"), None);
    assert_eq!(
        nats_url_credentials("nats://relay:p%40ss%3Aw@nats:4222"),
        Some(("relay".into(), Some("p@ss:w".into())))
    );
    assert_eq!(
        nats_url_credentials("tls://s3cret@nats:4222/x@y"),
        Some(("s3cret".into(), None))
    );
    assert_eq!(
        nats_url_credentials("relay:pw@nats"),
        Some(("relay".into(), Some("pw".into())))
    );
    assert_eq!(
        nats_url_credentials("nats://a:b%zz@n"),
        Some(("a".into(), Some("b%zz".into())))
    );
    assert_eq!(
        nats_url_credentials("nats://a:%\u{e9}x@n"),
        Some(("a".into(), Some("%\u{e9}x".into())))
    );
}

#[test]
fn validate_cluster_rejects_url_credentials_with_an_auth_flag() {
    let config = super::RelayConfig {
        nats_url: Some("nats://relay:pw@nats:4222".into()),
        nats_token: Some("t".into()),
        ..Default::default()
    };
    let err = config.validate_cluster().unwrap_err();
    assert!(err.contains("credentials in --nats-url"), "{err}");
}

use super::*;

#[test]
fn config_defaults_journal_backend_sqlite() {
    let config = RelayConfig::default();
    assert_eq!(config.journal_backend, "sqlite");
}

#[test]
fn config_defaults_defra_url_none() {
    let config = RelayConfig::default();
    assert!(config.defra_url.is_none());
}

#[test]
fn config_defaults_lenses_none() {
    let config = RelayConfig::default();
    assert!(config.lenses.is_none());
}

#[test]
fn config_defaults_app_config_none() {
    let config = RelayConfig::default();
    assert!(config.app_config.is_none());
}

/// An app config that cannot be read or parsed is an error to report,
/// not a panic.
#[test]
fn a_bad_app_config_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.json");
    let cli = Cli::parse_from(["clasp-relay", "--app-config", missing.to_str().unwrap()]);
    let Err(err) = RelayConfig::try_from(cli) else {
        panic!("accepted");
    };
    assert!(err.contains("Failed to read app config"), "{err}");

    let broken = dir.path().join("broken.json");
    std::fs::write(&broken, "{ not json").unwrap();
    let cli = Cli::parse_from(["clasp-relay", "--app-config", broken.to_str().unwrap()]);
    let Err(err) = RelayConfig::try_from(cli) else {
        panic!("accepted");
    };
    assert!(err.contains("Failed to parse app config"), "{err}");
}

#[test]
fn config_defaults_network() {
    let config = RelayConfig::default();
    assert_eq!(config.ws_port, 7330);
    assert_eq!(config.host, "0.0.0.0");
    assert_eq!(config.name, "CLASP Relay");
    assert!(!config.no_websocket);
    assert!(config.auth_port.is_none());
    assert!(config.health_port.is_none());
}

#[test]
fn config_defaults_sessions() {
    let config = RelayConfig::default();
    assert_eq!(config.max_sessions, 1000);
    assert_eq!(config.session_timeout, 300);
}

#[test]
fn config_defaults_ttl() {
    let config = RelayConfig::default();
    assert!(!config.no_ttl);
    assert_eq!(config.param_ttl, 3600);
    assert_eq!(config.signal_ttl, 3600);
}

#[test]
fn config_defaults_persistence() {
    let config = RelayConfig::default();
    assert!(config.persist.is_none());
    assert_eq!(config.persist_interval, 30);
    assert!(!config.journal_memory);
    assert!(config.journal.is_none());
}

#[test]
fn config_defaults_federation() {
    let config = RelayConfig::default();
    assert!(config.federation_hub.is_none());
    assert!(config.federation_id.is_none());
    assert!(config.federation_namespace.is_empty());
    assert!(config.federation_token.is_none());
}

#[test]
fn config_defaults_caps() {
    let config = RelayConfig::default();
    assert!(config.trust_anchor.is_empty());
    assert_eq!(config.cap_max_depth, 5);
}

#[test]
fn config_defaults_rendezvous() {
    let config = RelayConfig::default();
    assert_eq!(config.rendezvous_port, 0, "off unless asked for");
    assert_eq!(config.rendezvous_ttl, 300);
}

#[test]
fn config_defaults_drain_timeout() {
    let config = RelayConfig::default();
    assert_eq!(config.drain_timeout, Duration::from_secs(30));
}

#[test]
fn config_defaults_mqtt_osc_namespaces() {
    let config = RelayConfig::default();
    assert_eq!(config.mqtt_namespace, "/mqtt");
    assert_eq!(config.osc_namespace, "/osc");
    assert!(config.mqtt_port.is_none());
    assert!(config.osc_port.is_none());
}

#[test]
fn config_defaults_no_validators() {
    let config = RelayConfig::default();
    assert!(config.write_validator.is_none());
    assert!(config.snapshot_filter.is_none());
}

#[test]
fn config_override_fields() {
    let config = RelayConfig {
        ws_port: 9000,
        auth_port: Some(9001),
        journal_backend: "defra".into(),
        defra_url: Some("http://localhost:9181".into()),
        no_ttl: true,
        drain_timeout: Duration::from_secs(60),
        ..Default::default()
    };
    assert_eq!(config.ws_port, 9000);
    assert_eq!(config.auth_port, Some(9001));
    assert_eq!(config.journal_backend, "defra");
    assert_eq!(config.defra_url.as_deref(), Some("http://localhost:9181"));
    assert!(config.no_ttl);
    assert_eq!(config.drain_timeout, Duration::from_secs(60));
    // Other fields retain defaults
    assert_eq!(config.host, "0.0.0.0");
    assert_eq!(config.max_sessions, 1000);
}

#[test]
fn cli_parses_defaults() {
    let cli = Cli::parse_from(["clasp-relay"]);
    assert_eq!(cli.ws_port, 7330);
    assert_eq!(cli.host, "0.0.0.0");
    assert_eq!(cli.journal_backend, "sqlite");
    assert!(cli.defra_url.is_none());
    assert!(cli.lenses.is_none());
    assert!(!cli.verbose);
    assert!(!cli.no_websocket);
    assert!(!cli.no_ttl);
    assert_eq!(RelayConfig::try_from(cli).unwrap().max_subscriptions, 1000);
}

/// The relay used to pass 100 here, which the router ignored in favor of
/// a fixed 1000; the default keeps 1000 now that the router reads it.
#[test]
fn cli_parses_max_subscriptions() {
    let cli = Cli::parse_from(["clasp-relay", "--max-subscriptions", "5"]);
    assert_eq!(RelayConfig::try_from(cli).unwrap().max_subscriptions, 5);
    let cli = Cli::parse_from(["clasp-relay"]);
    assert_eq!(RelayConfig::try_from(cli).unwrap().max_bus_subjects, 0, "unlimited");
    let cli = Cli::parse_from(["clasp-relay", "--max-bus-subjects", "500"]);
    assert_eq!(RelayConfig::try_from(cli).unwrap().max_bus_subjects, 500);
}

#[test]
fn cli_parses_no_bus_state_sync() {
    let cli = Cli::parse_from(["clasp-relay"]);
    assert!(!RelayConfig::try_from(cli).unwrap().no_bus_state_sync, "on by default");
    let cli = Cli::parse_from(["clasp-relay", "--no-bus-state-sync"]);
    assert!(RelayConfig::try_from(cli).unwrap().no_bus_state_sync);
}

#[test]
fn cli_parses_custom_ports() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--ws-port", "9000",
        "--auth-port", "9001",
        "--mqtt-port", "1883",
        "--osc-port", "9000",
    ]);
    assert_eq!(cli.ws_port, 9000);
    assert_eq!(cli.auth_port, Some(9001));
    assert_eq!(cli.mqtt_port, Some(1883));
    assert_eq!(cli.osc_port, Some(9000));
}

#[test]
fn cli_parses_journal_backend_defra() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--journal-backend", "defra",
        "--defra-url", "http://defra:9181",
    ]);
    assert_eq!(cli.journal_backend, "defra");
    assert_eq!(cli.defra_url.as_deref(), Some("http://defra:9181"));
}

#[test]
fn cli_parses_lenses_path() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--lenses", "/etc/clasp/lenses.json",
    ]);
    assert_eq!(cli.lenses, Some(PathBuf::from("/etc/clasp/lenses.json")));
}

#[test]
fn cli_parses_federation_flags() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--federation-hub", "ws://hub:7330",
        "--federation-id", "leaf-1",
        "--federation-namespace", "/audio/**",
        "--federation-namespace", "/video/**",
        "--federation-token", "secret",
    ]);
    assert_eq!(cli.federation_hub.as_deref(), Some("ws://hub:7330"));
    assert_eq!(cli.federation_id.as_deref(), Some("leaf-1"));
    assert_eq!(cli.federation_namespace, vec!["/audio/**", "/video/**"]);
    assert_eq!(cli.federation_token.as_deref(), Some("secret"));
}

#[test]
fn cli_parses_boolean_flags() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--verbose",
        "--no-websocket",
        "--no-ttl",
        "--journal-memory",
    ]);
    assert!(cli.verbose);
    assert!(cli.no_websocket);
    assert!(cli.no_ttl);
    assert!(cli.journal_memory);
}

#[test]
fn cli_to_relay_config_preserves_fields() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--ws-port", "8000",
        "--name", "Test Relay",
        "--no-ttl",
        "--journal-backend", "defra",
        "--defra-url", "http://localhost:9181",
        "--drain-timeout", "60",
    ]);
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!(config.ws_port, 8000);
    assert_eq!(config.name, "Test Relay");
    assert!(config.no_ttl);
    assert_eq!(config.journal_backend, "defra");
    assert_eq!(config.defra_url.as_deref(), Some("http://localhost:9181"));
    assert_eq!(config.drain_timeout, Duration::from_secs(60));
}

#[test]
fn cli_port_alias_works() {
    // --port is an alias for --ws-port
    let cli = Cli::parse_from(["clasp-relay", "--port", "9999"]);
    assert_eq!(cli.ws_port, 9999);
}

#[test]
fn config_defaults_cluster() {
    let config = RelayConfig::default();
    assert_eq!(config.state_backend, "memory");
    assert!(config.pod_id.is_none());
    assert!(config.nats_url.is_none());
    assert!(config.nats_user.is_none());
    assert!(config.nats_password.is_none());
    assert!(config.nats_token.is_none());
    assert!(config.nats_creds.is_none());
    assert!(config.nats_tls_ca.is_none());
    assert!(!config.nats_require_tls);
    assert!(config.validate_cluster().is_ok());
}

#[test]
fn cli_parses_cluster_flags() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--pod-id", "relay-0",
        "--nats-url", "nats://nats:4222",
        "--nats-user", "relay",
        "--nats-password", "secret",
        "--nats-tls-ca", "/etc/nats/ca.pem",
        "--nats-require-tls",
        "--state-backend", "defra",
    ]);
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!(config.pod_id.as_deref(), Some("relay-0"));
    assert_eq!(config.nats_url.as_deref(), Some("nats://nats:4222"));
    assert_eq!(config.nats_user.as_deref(), Some("relay"));
    assert_eq!(config.nats_password.as_deref(), Some("secret"));
    assert_eq!(config.nats_tls_ca, Some(PathBuf::from("/etc/nats/ca.pem")));
    assert!(config.nats_require_tls);
    assert_eq!(config.state_backend, "defra");
    assert!(config.validate_cluster().is_ok());
}

#[test]
fn cli_parses_nats_token_and_creds() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--nats-url", "nats://nats:4222",
        "--nats-token", "t0ken",
    ]);
    assert_eq!(cli.nats_token.as_deref(), Some("t0ken"));

    let cli = Cli::parse_from([
        "clasp-relay",
        "--nats-url", "nats://nats:4222",
        "--nats-creds", "/etc/nats/relay.creds",
    ]);
    assert_eq!(cli.nats_creds, Some(PathBuf::from("/etc/nats/relay.creds")));
}

#[test]
fn signed_token_flags_parse_and_need_auth_port() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--token-signing-key", "/etc/clasp/token.key",
        "--token-verify-key", "/etc/clasp/old.key",
        "--token-verify-key", "/etc/clasp/older.pub",
    ]);
    assert_eq!(cli.token_signing_key, Some(PathBuf::from("/etc/clasp/token.key")));
    assert_eq!(cli.token_verify_key.len(), 2);

    let no_auth = RelayConfig {
        token_signing_key: Some("/k".into()),
        ..Default::default()
    };
    assert!(no_auth.validate_cluster().unwrap_err().contains("--auth-port"));

    let verify_only = RelayConfig {
        auth_port: Some(7350),
        token_verify_key: vec!["/k".into()],
        ..Default::default()
    };
    assert!(verify_only
        .validate_cluster()
        .unwrap_err()
        .contains("needs --token-signing-key"));

    let ok = RelayConfig {
        auth_port: Some(7350),
        token_signing_key: Some("/k".into()),
        ..Default::default()
    };
    assert_eq!(ok.validate_cluster().is_ok(), cfg!(feature = "caps"));
}

#[test]
fn validate_cluster_rejects_user_without_password() {
    let config = RelayConfig {
        nats_url: Some("nats://nats:4222".into()),
        nats_user: Some("relay".into()),
        ..Default::default()
    };
    let err = config.validate_cluster().unwrap_err();
    assert!(err.contains("--nats-password"), "{err}");
}

#[test]
fn validate_cluster_rejects_two_auth_methods() {
    let config = RelayConfig {
        nats_url: Some("nats://nats:4222".into()),
        nats_token: Some("t".into()),
        nats_creds: Some(PathBuf::from("/x.creds")),
        ..Default::default()
    };
    let err = config.validate_cluster().unwrap_err();
    assert!(err.contains("--nats-token") && err.contains("--nats-creds"), "{err}");
}

#[test]
fn validate_cluster_rejects_nats_options_without_url() {
    for config in [
        RelayConfig { nats_token: Some("t".into()), ..Default::default() },
        RelayConfig { nats_require_tls: true, ..Default::default() },
        RelayConfig { nats_tls_ca: Some(PathBuf::from("/ca.pem")), ..Default::default() },
    ] {
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("--nats-url"), "{err}");
    }
}

#[test]
fn validate_cluster_rejects_unknown_state_backend() {
    let config = RelayConfig {
        state_backend: "redis".into(),
        ..Default::default()
    };
    let err = config.validate_cluster().unwrap_err();
    assert!(err.contains("redis"), "{err}");
}

#[test]
fn cli_parses_presence_flags() {
    let cli = Cli::try_parse_from([
        "clasp-relay",
        "--nats-url",
        "nats://nats:4222",
        "--redis-url",
        "redis://redis:6379",
        "--presence-ttl",
        "20",
        "--presence-heartbeat",
        "5",
    ])
    .unwrap();
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!(config.redis_url.as_deref(), Some("redis://redis:6379"));
    assert_eq!(config.presence_ttl, 20);
    assert_eq!(config.presence_heartbeat, 5);
    config.validate_cluster().unwrap();
}

#[test]
fn replay_flags_are_read() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--nats-url",
        "nats://nats:4222",
        "--replay-pattern",
        "/chat/**",
        "--replay-pattern",
        "/alerts/*",
        "--replay-max-age",
        "120",
        "--replay-max-bytes",
        "32M",
        "--replay-stream",
        "EVENTS",
        "--replay-replicas",
        "3",
    ]);
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!(config.replay_patterns, vec!["/chat/**", "/alerts/*"]);
    assert_eq!(config.replay_max_age, 120);
    assert_eq!(config.replay_max_bytes, 32 << 20);
    assert_eq!(config.replay_stream.as_deref(), Some("EVENTS"));
    assert_eq!(config.replay_replicas, Some(3));
    config.validate_cluster().unwrap();
}

#[test]
fn replay_is_off_by_default() {
    let config = RelayConfig::try_from(Cli::parse_from(["clasp-relay"])).unwrap();
    assert!(config.replay_patterns.is_empty());
    assert_eq!(config.replay_max_age, 600);
    assert_eq!(config.replay_max_bytes, 64 << 20);
    assert_eq!(config.replay_stream, None);
    assert_eq!(config.replay_replicas, None);
    assert_eq!(RelayConfig::default().replay_max_bytes, 64 << 20);
}

#[test]
fn sizes_take_a_unit() {
    assert_eq!(parse_size("1048576"), Ok(1 << 20));
    assert_eq!(parse_size("512K"), Ok(512 << 10));
    assert_eq!(parse_size("64m"), Ok(64 << 20));
    assert_eq!(parse_size("2GB"), Ok(2 << 30));
    for bad in ["", "M", "1T", "-1", "1.5G", "99999999999999G"] {
        assert!(parse_size(bad).is_err(), "{bad}");
    }
}

#[test]
fn validate_cluster_checks_the_replay_flags() {
    let with = |f: &dyn Fn(&mut RelayConfig)| {
        let mut config = RelayConfig {
            replay_patterns: vec!["/chat/**".into()],
            ..Default::default()
        };
        f(&mut config);
        config.validate_cluster()
    };
    assert!(with(&|_| {}).is_ok(), "an in-memory log needs no NATS");
    let bad_pattern = with(&|c| c.replay_patterns = vec!["chat/**".into()]).unwrap_err();
    assert!(bad_pattern.contains("--replay-pattern"), "{bad_pattern}");
    let no_nats = with(&|c| c.replay_stream = Some("S".into())).unwrap_err();
    assert!(no_nats.contains("--nats-url"), "{no_nats}");
    let no_pattern = with(&|c| {
        c.replay_patterns.clear();
        c.replay_replicas = Some(3);
    })
    .unwrap_err();
    assert!(no_pattern.contains("--replay-pattern"), "{no_pattern}");
    let zero_age = with(&|c| c.replay_max_age = 0).unwrap_err();
    assert!(zero_age.contains("--replay-max-age"), "{zero_age}");
    let zero_replicas = with(&|c| {
        c.nats_url = Some("nats://nats:4222".into());
        c.replay_replicas = Some(0);
    })
    .unwrap_err();
    assert!(zero_replicas.contains("--replay-replicas"), "{zero_replicas}");
}

#[test]
fn presence_defaults_are_off_with_a_30s_ttl() {
    let config = RelayConfig::default();
    assert!(config.redis_url.is_none());
    assert_eq!(config.presence_ttl, 30);
    assert_eq!(config.presence_heartbeat, 15);
}

#[test]
fn validate_cluster_rejects_presence_without_a_bus() {
    let config = RelayConfig {
        redis_url: Some("redis://redis:6379".into()),
        ..Default::default()
    };
    let err = config.validate_cluster().unwrap_err();
    assert!(err.contains("--nats-url"), "{err}");
}

#[test]
fn validate_cluster_rejects_a_heartbeat_not_below_the_ttl() {
    for heartbeat in [0, 30, 45] {
        let config = RelayConfig {
            nats_url: Some("nats://nats:4222".into()),
            redis_url: Some("redis://redis:6379".into()),
            presence_heartbeat: heartbeat,
            ..Default::default()
        };
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("--presence-heartbeat"), "{heartbeat}: {err}");
    }
}

#[test]
fn boot_pod_id_generated_is_unique_per_call() {
    let a = boot_pod_id(None);
    let b = boot_pod_id(None);
    assert!(a.starts_with("relay-"));
    assert_eq!(a.len(), "relay-".len() + 16);
    assert_ne!(a, b);
}

#[test]
fn boot_pod_id_keeps_the_name_and_adds_a_boot_suffix() {
    let a = boot_pod_id(Some("clasp-relay-0"));
    let b = boot_pod_id(Some("clasp-relay-0"));
    assert!(a.starts_with("clasp-relay-0-"), "{a}");
    let suffix = &a["clasp-relay-0-".len()..];
    assert_eq!(suffix.len(), 8);
    assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
    // The same stable name must never yield the same id twice: a restarted
    // pod has to look like a new pod to its peers.
    assert_ne!(a, b);
}

#[test]
fn boot_pod_id_treats_a_blank_name_as_unset() {
    assert!(boot_pod_id(Some("")).starts_with("relay-"));
    assert!(boot_pod_id(Some("  ")).starts_with("relay-"));
}

#[test]
fn trusted_proxies_are_parsed() {
    let cli = Cli::parse_from([
        "clasp-relay",
        "--trusted-proxy",
        "127.0.0.1",
        "--trusted-proxy",
        "10.0.0.0/8",
    ]);
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!(config.auth.trusted_proxies.len(), 2);
    assert!(config.auth.trusted_proxies[1].contains("10.9.9.9".parse().unwrap()));
    assert!(Cli::try_parse_from(["clasp-relay", "--trusted-proxy", "10.0.0.0/40"]).is_err());
}

#[test]
fn entity_token_max_age_defaults_to_30_days() {
    let from_cli = RelayConfig::try_from(Cli::parse_from(["clasp-relay"])).unwrap();
    assert_eq!(from_cli.auth.entity_token_max_age, 30 * 24 * 3600);
    assert_eq!(RelayConfig::default().auth.entity_token_max_age, 30 * 24 * 3600);
    assert!(RelayConfig::default().auth.check(None, false, 86400).is_ok());
}

#[test]
fn rate_limit_is_on_by_default_and_set_by_flags() {
    let cli = Cli::parse_from(["clasp-relay"]);
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!((config.rate.per_second, config.rate.burst), (1000, 0));
    let cli = Cli::parse_from(["clasp-relay", "--rate-limit", "120", "--rate-burst", "600"]);
    let config = RelayConfig::try_from(cli).unwrap();
    assert_eq!((config.rate.per_second, config.rate.burst), (120, 600));
}

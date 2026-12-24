---
title: QUIC
description: UDP-based transport with TLS built in, for native programs
order: 3
---

# QUIC Transport

QUIC runs over UDP with TLS 1.3 built in. The relay can serve it next to WebSocket.

## Who Can Use It

The CLASP client libraries (JavaScript, Python, Rust `clasp-client`) connect over **WebSocket only**; a `quic://` URL does not work in any of them. Browsers cannot open a QUIC connection to the relay either. QUIC is for Rust programs that use the `clasp-transport` crate and the CLASP codec themselves.

One limit to know first: the receiver hands on what each read of the QUIC stream returns and does not split or join CLASP frames. Two frames sent close together can arrive in one read, and a large frame in several, and messages are then lost. **Use WebSocket** unless you control both ends and send small messages one at a time.

## Relay Configuration

QUIC is off unless `--quic-port` is given, and needs a certificate:

```bash
clasp-relay \
  --quic-port 7331 \
  --cert /etc/certs/relay.crt \
  --key /etc/certs/relay.key
```

The relay needs the `quic` feature (in `full` and the Docker image). `--cert` and `--key` apply to QUIC here; the WebSocket port stays plaintext without `--ws-tls` (see [TLS Setup](../auth/tls.md)). The relay reads the certificate for QUIC at startup, so restart it after a renewal.

For development, generate a self-signed certificate:

```bash
openssl req -x509 -newkey rsa:4096 \
  -keyout key.pem -out cert.pem \
  -days 365 -nodes \
  -subj "/CN=localhost"
```

## Rust Transport API

```rust
use clasp_transport::quic::{QuicConfig, QuicTransport};

let client = QuicTransport::new_client_with_config(QuicConfig::with_system_roots())?;
let connection = client.connect("192.0.2.10:7331".parse()?, "relay.example.com").await?;
let (sender, mut receiver) = connection.open_bi().await?;
```

`sender` and `receiver` have the same traits as every other transport. The certificate is checked against the system's authorities by default. For another authority pass its DER certificate to `QuicConfig::with_custom_roots(vec![ca_der])`. `QuicConfig::insecure()` skips the check and is for development only.

The transport does not use 0-RTT: every connection makes a full handshake.

## Limits

A server holds each QUIC peer to the same bounds as a WebSocket peer. They are set with `QuicTransport::with_limits(QuicLimits { .. })`:

- `max_queued_bytes` (1 MiB): past it, parameters, streams and events follow their drop policy.
- `max_reliable_bytes` (8 MiB): replies and snapshots are never dropped, but one that would take the queue past this closes the connection.
- `write_timeout` (30 s): a write that makes no progress this long closes the connection.
- `handshake_timeout` (10 s) and `max_pending_handshakes` (1024): a new connection must finish its handshake and open its CLASP stream within the deadline, and at most this many do so at once. A client that connects and stalls holds up no one else.

The router's `max_sessions` applies to QUIC as to WebSocket: past it, new connections are refused at the handshake.

## Comparison with WebSocket

| Aspect | WebSocket | QUIC |
|--------|-----------|------|
| Underlying protocol | TCP | UDP |
| Encryption | Optional | Always (TLS 1.3) |
| CLASP client libraries | All | None |
| Browser support | Full | None |
| Firewall traversal | Easy | May be blocked (UDP) |

## Troubleshooting

**Connection fails**: Check that UDP is allowed on the port. Many corporate firewalls block it. Then check that the certificate is valid for the server name you pass.

**Can't connect from a browser or an SDK**: They use WebSocket. Connect to the relay's `--ws-port`.

## See Also

- [WebSocket Transport](websocket.md): what every client library uses
- [Core Concepts: Transports](../core/transports.md): how transports fit into CLASP

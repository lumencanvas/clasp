---
title: TLS Setup
description: Enable TLS encryption for CLASP connections
order: 5
---

# TLS Setup

TLS encrypts the traffic between clients and the relay. Use it whenever tokens or data cross a network you do not control. QUIC always uses it.

## Relay Configuration

For WebSocket, end TLS at a reverse proxy (next section), or in the relay with `--ws-tls` and a PEM certificate and key:

```bash
clasp-relay --ws-tls --cert /path/to/cert.pem --key /path/to/key.pem
```

Clients then connect with `wss://` to `--ws-port`. The startup log shows `WebSocket: wss://...`.

**`--cert` and `--key` alone do not turn on `wss://`.** They only name the files. Three options use them:

| Option | What becomes TLS |
|---|---|
| `--ws-tls` | WebSocket on `--ws-port` |
| `--quic-port` | QUIC |
| `--mqtt-port` with `--mqtt-tls` | MQTT, which then accepts TLS only |

With `--quic-port` or `--mqtt-tls` but no `--ws-tls`, the WebSocket port stays plaintext. With none of the three, the relay warns that the certificate is not used. MQTT needs `--mqtt-tls` for TLS: in 4.5, `--cert` and `--key` were for QUIC only, and a 4.5 command line keeps MQTT in the clear.

The relay does not get certificates itself. It picks up a renewed certificate for `--ws-tls` within a minute, without a restart. For QUIC and MQTT, restart the relay after a renewal.

## Health probes with `--ws-tls`

On a `--ws-tls` port the relay answers a plain HTTP request with 200, but an HTTPS request that is not a WebSocket upgrade gets an empty reply. A load balancer that probes over HTTPS therefore marks the relay as down. Probe over plain HTTP, or better, use the health port, which is plain HTTP and also knows when the relay is draining:

```bash
clasp-relay --ws-tls --cert cert.pem --key key.pem --health-port 7360 --health-host 0.0.0.0
curl http://localhost:7360/readyz
```

## Let's Encrypt (Production)

For production deployments, use Caddy as a reverse proxy to get automatic TLS certificate issuance and renewal.

Caddyfile:

```
relay.yourdomain.com {
  reverse_proxy localhost:7330
}
```

Start Caddy and it handles certificates automatically. Clients connect to `wss://relay.yourdomain.com`.

This approach keeps the relay simple (no TLS termination) while providing trusted certificates with automatic renewal.

## Self-Signed (Development)

Generate a self-signed certificate with OpenSSL:

```bash
openssl req -x509 -newkey rsa:4096 -keyout key.pem -out cert.pem \
  -days 365 -nodes -subj '/CN=localhost'
```

Start the relay:

```bash
clasp-relay --ws-tls --cert cert.pem --key key.pem
```

Note: clients must disable certificate verification when using self-signed certificates, since the certificate is not issued by a trusted CA.

## mkcert (Development)

mkcert creates locally-trusted development certificates. Your system and browsers will trust these certificates without any overrides.

```bash
brew install mkcert  # macOS; see mkcert docs for other platforms
mkcert -install
mkcert localhost 127.0.0.1 ::1
# Creates localhost+2.pem and localhost+2-key.pem
```

Start the relay with the generated files:

```bash
clasp-relay --ws-tls --cert localhost+2.pem --key localhost+2-key.pem
```

This is the recommended approach for local development since mkcert certificates are trusted by your system's certificate store without requiring clients to disable verification.

## Client Connection

All CLASP SDKs support TLS. Use a `wss://` URL instead of `ws://`.

**JavaScript:**

```javascript
const client = await new ClaspBuilder('wss://relay.yourdomain.com')
  .withToken('cpsk_abc123...')
  .connect();
```

**Python:**

```python
client = Clasp('wss://relay.yourdomain.com', token='cpsk_abc123...')
await client.connect()
```

**Rust:**

```rust
let client = Clasp::builder("wss://relay.yourdomain.com")
    .token("cpsk_abc123...")
    .connect().await?;
```

All SDKs auto-negotiate TLS when the `wss://` scheme is used.

## QUIC

QUIC transport requires TLS. Enable QUIC by specifying a port alongside the certificate and key:

```bash
clasp-relay --quic-port 7331 --cert cert.pem --key key.pem
```

The relay needs the `quic` feature (in `full` and the Docker image). The CLASP client libraries connect over WebSocket; see [QUIC](../transports/quic.md) for who can use this port.

## Docker

Mount certificate files as read-only volumes. The relay runs as uid 999 and must be able to read the key:

```bash
docker run -p 7330:7330 \
  -v /path/to/certs:/certs:ro \
  clasp-relay --ws-tls --cert /certs/cert.pem --key /certs/key.pem
```

For Docker Compose:

```yaml
services:
  relay:
    image: clasp-relay
    ports:
      - "7330:7330"
    volumes:
      - ./certs:/certs:ro
    command: --ws-tls --cert /certs/cert.pem --key /certs/key.pem
```

## Troubleshooting

| Problem | Cause | Fix |
|---------|-------|-----|
| Certificate not trusted | Self-signed or unknown CA | Use a trusted CA, mkcert for dev, or disable verification in dev clients |
| Hostname mismatch | CN/SAN does not match connection URL | Regenerate cert with correct hostname in CN or SAN |
| Certificate expired | Cert past its validity period | Renew the certificate; use Caddy for auto-renewal |
| TLS handshake fails on `wss://` | The port serves plaintext: `--cert` and `--key` were given without `--ws-tls` | Add `--ws-tls` |
| Load balancer marks the relay as down | It probes a `--ws-tls` port over HTTPS | Probe `--health-port` over HTTP |
| Mixed `ws://` and `wss://` | Client scheme does not match relay config | Use `wss://` when TLS is enabled, `ws://` when it is not |

## Next Steps

- [Auth Overview](../auth/README.md): token types and security modes
- [CPSK Tokens](cpsk.md): combine TLS with token authentication

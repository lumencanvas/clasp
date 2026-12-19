# clasp-presence

Session presence for a CLASP cluster: which pod holds a session's connection.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

Each pod registers the sessions it accepts under its pod id with a TTL, refreshes them with a heartbeat, and removes them when they end. An entry that is not refreshed expires, so a crashed pod's sessions disappear on their own.

- `PresenceStore`: the trait.
- `NoopPresence`: the default, for a single pod.
- `InMemoryPresence`: for tests and several routers in one process.
- `RedisPresence` (feature `redis`, with TLS `redis-tls`): Redis 6.2+ or Valkey. Writes are fenced, so a stale pod cannot remove a newer owner's entry.
- `conformance` (feature `conformance`): tests any store must pass.

A cluster does not need presence for P2P signals: session ids carry a token of their pod, so signals reach the right pod over NATS alone. Presence adds a 404 for a session on a pod that crashed. `clasp-relay --redis-url` wires it in.

```toml
[dependencies]
clasp-presence = { version = "5.0", features = ["redis"] }
```

See [Running a Cluster](https://github.com/lumencanvas/clasp/blob/main/docs/deployment/cluster.md#presence-and-direct-messages).

## License

MIT OR Apache-2.0

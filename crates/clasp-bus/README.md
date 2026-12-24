# clasp-bus

The signal bus a CLASP router uses to reach subscribers on other pods of a cluster.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

- `SignalBus`, with `LocalSignalBus`, the in-process default: one router, no dependencies.
- `NatsSignalBus` (feature `nats`): the same trait over NATS, so a signal published on one pod reaches subscribers on another.
- `subject`: how CLASP addresses map to NATS subjects. `SignalDeduper`: forwards each signal once when a transport delivers it once per matching subscription.
- `JetStreamLog` (feature `nats`): the cluster-wide event log behind `--replay-pattern`.
- `param_kv` (feature `nats`): parameter state in JetStream key-value buckets (`--state-backend kv`).
- `state_sync`: how a pod asks the others for the values of a subject it starts to need.

Most users never call this crate: `clasp-relay --nats-url` wires it in. To embed it, give a `NatsSignalBus` to `clasp-router`'s `Router::with_signal_bus`.

```toml
[dependencies]
clasp-bus = { version = "5.0", features = ["nats"] }
```

See [Running a Cluster](https://github.com/lumencanvas/clasp/blob/main/docs/deployment/cluster.md).

## License

MIT OR Apache-2.0

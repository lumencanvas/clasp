# clasp-industrial

Industrial protocol gateways for [CLASP](https://clasp.to). A PLC, meter or
drive becomes a set of params under one namespace: each point is polled,
published when it changes, and announced with its type, unit and range, so
any CLASP app, console or bridge can read it without knowing the protocol.

Protocols in this release:

| Protocol | Feature | Talks to |
|---|---|---|
| `modbus` | `modbus` (default) | Modbus TCP, or RTU frames over TCP for serial gateways |
| `modbus-rtu` | `modbus-rtu` | Modbus RTU on a serial port |

Modbus runs on [tokio-modbus](https://crates.io/crates/tokio-modbus).

## Quick start

A gateway is a `clasp_bridge::Bridge`, built from a protocol name, the
device's address and JSON options. Hosts run it against a router like any
other bridge.

```rust
use clasp_bridge::BridgeSpec;
use serde_json::json;

let bridge = clasp_industrial::create_bridge(BridgeSpec {
    id: "press1".into(),
    protocol: "modbus".into(),
    addr: "10.0.0.5:502".into(),
    options: Some(json!({
        "namespace": "/plant/press1",
        "unit": 1,
        "interval_ms": 500,
        "points": [
            {"name": "count", "source": "40001"},
            {"name": "temp", "source": "hr:2", "type": "float32", "unit": "C"},
            {"name": "speed", "source": "40011", "type": "int32", "order": "CDAB",
             "scale": {"gain": 0.1}, "access": "readwrite", "range": [0, 3000]}
        ]
    })),
    ..Default::default()
})?;
```

`/plant/press1/count`, `/plant/press1/temp` and `/plant/press1/speed` are
then params on the router.

## Points

| Field | Meaning |
|---|---|
| `name` | Unique on the device: letters, digits, `_`, `-`, `.` |
| `source` | Where on the device, in the protocol's syntax |
| `address` | Where under the namespace (default: the name), such as `tank/level` |
| `type` | `bool`, `int16`, `uint16`, `int32`, `uint32`, `int64`, `uint64`, `float32`, `float64`, `bcd16`, `bcd32`, `string` (with `length` in bytes). IEC names (`int`, `dint`, `real`, `lreal`, `word`, `dword`) work too |
| `order` | `ABCD` (default, big endian), `CDAB` (words swapped), `BADC` (bytes swapped), `DCBA` (little endian) |
| `scale` | `{"gain": 0.1, "offset": 0}` or `{"raw": [0, 27648], "eng": [0, 100]}` |
| `deadband` | Publish only changes this big: a number, or a percent of `range` like `"2%"` |
| `unit`, `range`, `description` | Announced; `range` also bounds writes |
| `access` | `read` (default), `write` or `readwrite` |
| `group` | A poll group from `groups` |
| `arm` | Seconds: a write must follow arming the point |

Points can also come as CSV in `points_csv`, with a header row naming the
columns: `name`, `source`, and any of `address`, `type`, `length`, `order`,
`gain`, `offset`, `deadband`, `unit`, `min`, `max`, `access`, `group`,
`arm`, `description`. `points_from_csv` reads the same table.

## Device options

| Option | Meaning |
|---|---|
| `namespace` | Where the points live (default `/modbus`) |
| `interval_ms` | How often the default group is read (1000) |
| `groups` | More poll groups: `{"fast": 100, "slow": 10000}` |
| `writes` | Writes reach the device only when this is `true` |
| `max_gap` | Unread registers allowed inside one block read (0) |
| `max_block` | The most registers one read takes |

## What else is published

- `<namespace>/_status`: `state` (`connecting`, `up`, `down`, `stopped`),
  `since`, `error`, `target`, point and bad counts, poll and write counters
  and the last write.
- `<namespace>/_quality/<point>`: why a point is bad (the device refused its
  read, or the bytes are not a value), set back to null when it is good. A
  good point costs nothing extra.
- `<namespace>/_arm/<point>`: set to true to arm a point that has `arm`.

## Writes

A write is a SET of the point's address. It reaches the device only if the
point is `write` or `readwrite`, the device has `"writes": true`, the point
was armed in time when it asks for that, and the value fits the type and
`range`. Anything else is refused: logged, counted in `_status`, and the
device's value is put back at the address. Readable points are read back
at once after a write.

The device is the source of truth. Values a router held from before a
restart are compared with the device and corrected, never written: the
gateway says so through `Bridge::sends_held_values`, and CLASP's bridge host
keeps those values apart from new writes.

## Modbus

Sources take two spellings:

- Modicon numbers, from 1: `00001` coils, `10001` discrete inputs, `30001`
  input registers, `40001` holding registers; six digits (`400001` to
  `465536`) for the whole range.
- A table and an address from 0: `coil:0`, `di:0`, `ir:0`, `hr:0` (also
  `0x:`, `1x:`, `3x:`, `4x:`), decimal or hex (`hr:0x10`).

`40001.3` or `hr:0.3` is one bit of a register (written with function 22).
`40001@2` reads unit 2 instead of the device's, for a gateway with several
devices behind it.

Options: `unit` (1), `timeout_ms` (1000), `write_multiple` (write one
register with function 16 instead of 6), `framing` (`tcp` or `rtu` over
TCP), and for `modbus-rtu` `baud` (19200), `parity` (`even`), `data_bits`
(8) and `stop_bits` (1).

A block read the device refuses is split into one read per point for good,
so one missing register marks only its own point bad. Over TCP a timeout
drops the connection and reconnects; on a serial line it marks the points
of the unit that did not answer.

## Adding a protocol

A protocol whose device has memory in areas (Modbus, S7, SLMP, FINS) is a
`Memory`: it names its areas (unit, read limit, writable), places a source
in one, and moves bytes. `MemoryDriver` makes a driver of it, with block
planning, splitting a refused block, decoding and encoding shared.

A protocol whose points are typed tags (OPC UA, Logix, ADS, BACnet) is a
`Driver` itself: it gives a `Reading` (good, uncertain with why, or bad
with why) for each point of a poll group, or sends them as the device
reports changes (`pushes`), and writes one checked value. It says what a
source may be through `Sources`, so mistakes are found before anything
connects.

Either way the gateway does the rest: scaling, deadbands, status,
quality, the write checks, reconnecting, and keeping held values from
being written.

## License

MIT OR Apache-2.0

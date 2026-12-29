<p align="center">
  <img src="assets/logo.svg" alt="CLASP logo" width="120" />
</p>

<h1 align="center">CLASP</h1>

<p align="center">
  <strong>Creative Low-Latency Application Streaming Protocol</strong>
</p>

<p align="center">
  <a href="https://github.com/lumencanvas/clasp/actions/workflows/ci.yml"><img src="https://github.com/lumencanvas/clasp/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://crates.io/crates/clasp-cli"><img src="https://img.shields.io/crates/v/clasp-cli.svg" alt="crates.io"></a>
  <a href="https://www.npmjs.com/package/@clasp-to/core"><img src="https://img.shields.io/npm/v/@clasp-to/core.svg" alt="npm"></a>
  <a href="https://pypi.org/project/clasp-to/"><img src="https://img.shields.io/pypi/v/clasp-to.svg" alt="PyPI"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg" alt="License"></a>
</p>

<p align="center">
  <a href="https://clasp.to">Website</a> |
  <a href="https://docs.clasp.to">Documentation</a> |
  <a href="https://clasp.to/playground">Playground</a> |
  <a href="docs/reference/upgrading-to-5.0.md">Upgrading to 5.0</a>
</p>

CLASP is a server and a set of client libraries for sharing live state between apps and devices. Browsers, Python scripts and Rust programs connect to one relay, write values to addresses such as `/lights/desk/brightness`, and subscribe to the ones they care about. Bridges connect OSC, MIDI, DMX, Art-Net, sACN, MQTT and HTTP to the same addresses, and industrial ones connect PLCs and plant systems: Modbus, OPC UA, Siemens S7, Allen-Bradley, BACnet, IEC 61850 and more.

People use it for stage and installation control, multiplayer web pages, dashboards, and sensors and machines that have to talk to show equipment or to each other.

<p align="center">
  <img src="site/public/screenshots/patchbay-plant.png" alt="CLASP Bridge patchbay: an iPad running TouchOSC and a Modbus PLC on the left, cabled to Resolume, Art-Net stage lights and a WebSocket dashboard on the right, with live values on every jack" width="900" />
</p>
<p align="center"><em>CLASP Bridge, the desktop patchbay. An iPad's faders drive Resolume and the front wash, and a press line PLC's temperature turns the stage lights from blue to red, all live.</em></p>

## Try it

Start a relay:

```bash
docker run -p 7330:7330 ghcr.io/lumencanvas/clasp-relay
```

Save this as `index.html` and open it in two browser windows. Moving the slider in one moves it in the other, and a window you open later starts at the current value.

```html
<input id="slider" type="range" min="0" max="1" step="0.01">
<script src="https://unpkg.com/@clasp-to/core"></script>
<script type="module">
  const clasp = await new CLASP.ClaspBuilder('ws://localhost:7330').withName('Slider').connect()

  clasp.on('/demo/slider', (value) => { slider.value = value })
  slider.oninput = () => clasp.set('/demo/slider', Number(slider.value))
</script>
```

This relay accepts everyone who can reach it. [Turn on auth](docs/auth/README.md) before you put one on the internet.

## The idea

Every message has an address and one of five types. The type tells the router how to treat it.

| Type | For | Late joiners get it | When a client is too slow |
|------|-----|---------------------|---------------------------|
| Param | Faders, settings, presence | Yes, the current value | Older values are skipped, the newest arrives |
| Event | Button presses, cues, chat messages | With [replay](docs/core/replay.md) on | The client is told it missed some |
| Stream | Sensor and motion data | No | Old values are dropped |
| Gesture | Touch and pen input: start, move, end | No | Moves are merged |
| Timeline | Keyframes that clients play back | No | Old ones are dropped |

Subscriptions can use wildcards: `/lights/*/brightness` or `/lights/**`.

## Clients

| Language | Install | Docs |
|----------|---------|------|
| JavaScript, TypeScript | `npm install @clasp-to/core` | [JavaScript](docs/sdk/javascript.md) |
| Python | `pip install clasp-to` | [Python](docs/sdk/python.md) |
| Rust | `cargo add clasp-client clasp-core` | [Rust](docs/sdk/rust.md) |
| Arduino, embedded Rust (early) | See the docs | [Arduino](docs/sdk/arduino.md), [embedded](docs/sdk/embedded.md) |

`@clasp-to/sdk` is a smaller API on top of `core`, and `@clasp-to/crypto` adds end-to-end encryption.

```python
import asyncio
from clasp import ClaspBuilder

async def main():
    clasp = await ClaspBuilder('ws://localhost:7330').with_name('Sensor').connect()

    @clasp.on('/lights/*/brightness')
    def changed(value, address):
        print(address, value)

    await clasp.set('/lights/desk/brightness', 0.8)
    await asyncio.sleep(1)
    await clasp.close()

asyncio.run(main())
```

```rust
use clasp_client::ClaspBuilder;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let clasp = ClaspBuilder::new("ws://localhost:7330").name("Desk").connect().await?;

    clasp.subscribe("/lights/**", |value, address| println!("{address} = {value:?}")).await?;
    clasp.set("/lights/desk/brightness", 0.8).await?;

    tokio::signal::ctrl_c().await?;
    Ok(())
}
```

## Connect your gear

A bridge is a small program that joins one protocol to the relay. Install the command line tool and run one bridge for each protocol:

```bash
cargo install clasp-cli

clasp bridge -b osc -a 0.0.0.0:9000 --output 192.168.1.20:9000   # TouchOSC, Max, Resolume
clasp bridge -b midi                    # the default MIDI ports
clasp sub "/**"                         # watch everything arrive
```

The OSC message `/1/fader1` shows up at `/osc/1/fader1`. Writing to an address under `/osc` sends OSC to the host and port given with `--output`; without it the OSC bridge only receives.

Bridges share addresses, they do not guess what should control what. To make a fader drive a light, add a [rule](docs/server/rules.md) to the relay. The [TouchOSC to lights](docs/protocols/touchosc-to-lights.md) guide does this from start to finish.

| Protocol | Receives | Sends | Notes |
|----------|----------|-------|-------|
| [OSC](docs/protocols/osc.md) | Yes | Yes | UDP |
| [MIDI](docs/protocols/midi.md) | Yes | Yes | Notes, CC, pitch bend, program change. No sysex |
| [Art-Net](docs/protocols/artnet.md), [sACN](docs/protocols/sacn.md) | Yes | Yes | Several universes |
| [DMX](docs/protocols/dmx.md) | No | Yes | ENTTEC DMX USB Pro and Open DMX USB |
| [MQTT](docs/protocols/mqtt.md) | Yes | Yes | 3.1.1, TLS. The relay can also serve MQTT clients itself |
| [HTTP](docs/protocols/http.md), [WebSocket](docs/protocols/websocket.md) | Yes | Yes | JSON |

There is also a [desktop app](https://github.com/lumencanvas/clasp/releases/latest), CLASP Bridge, for macOS, Windows and Linux: a patchbay where you plug in what sends and what receives and draw cables between them, with a relay running on the same computer. See the [Bridge guide](docs/getting-started/bridge-app.md). The macOS app is signed and notarized; the Windows and Linux downloads are not signed yet, so Windows will warn you.

<table>
  <tr>
    <td width="50%"><img src="site/public/screenshots/patchbay-cable.png" alt="A cable selected on the patchbay: the PLC's temperature, 18 to 26 C, mapped to the red channel, 0 to 255, with an S-curve feel and smoothing" /></td>
    <td width="50%"><img src="site/public/screenshots/patchbay-night.png" alt="The same patch in the night skin" /></td>
  </tr>
  <tr>
    <td><em>Click a cable to shape it: map the range, pick a feel, smooth or flip it.</em></td>
    <td><em>The same patch in the night skin.</em></td>
  </tr>
</table>

<p align="center">
  <img src="site/public/screenshots/industrial.png" alt="CLASP Bridge editing an OPC UA server's points, beside a Logix PLC, an S7 PLC and a Modbus meter" width="860" />
</p>
<p align="center"><em>Industrial devices in the Bridge app: points read from a PLC or server, each a jack to cable from.</em></p>

### Industrial protocols

The same bridges reach factory and building equipment. Each device's points (registers, tags, nodes, data attributes) become addresses under its namespace, with quality and status alongside, and writes go only to the points you mark writable. See [Industrial protocols](docs/protocols/industrial.md) for the list and what each was tested against.

| Family | Protocols |
|--------|-----------|
| PLCs | [Modbus](docs/protocols/modbus.md) TCP and RTU, [Siemens S7](docs/protocols/s7.md), [Allen-Bradley Logix](docs/protocols/logix.md), [Beckhoff ADS](docs/protocols/ads.md), [Mitsubishi MELSEC](docs/protocols/melsec.md), [Omron FINS](docs/protocols/fins.md) |
| Plant and SCADA | [OPC UA](docs/protocols/opcua.md) client and server, [OPC UA PubSub](docs/protocols/opcua-pubsub.md), [Sparkplug B](docs/protocols/sparkplug.md), [MTConnect](docs/protocols/mtconnect.md) |
| Buildings and meters | [BACnet/IP](docs/protocols/bacnet.md), [KNX](docs/protocols/knx.md), [M-Bus](docs/protocols/mbus.md) |
| Power | [IEC 61850](docs/protocols/iec61850.md) MMS and [GOOSE](docs/protocols/iec61850-goose.md), [IEC 60870-5-104](docs/protocols/iec104.md) |
| Vehicles and machines | [CAN with DBC files](docs/protocols/can.md), [J1939](docs/protocols/j1939.md), [CANopen](docs/protocols/canopen.md) |
| Wireless sensors | [Zigbee2MQTT](docs/protocols/zigbee2mqtt.md), [Z-Wave JS UI](docs/protocols/zwave-js-ui.md), [LoRaWAN](docs/protocols/lorawan.md) through ChirpStack or The Things Network |

## Run it for real

- **[Deploy a relay](docs/deployment/README.md)** with Docker, on a plain server or from a script for DigitalOcean.
- **[Production checklist](docs/deployment/production-checklist.md)**: TLS, auth, limits, backups, monitoring.
- **[Auth](docs/auth/README.md)**: user and guest tokens with read and write scopes, signed capability tokens you can hand out offline, and [end-to-end encryption](docs/auth/e2e-encryption.md).
- **[Keep state](docs/server/persistence.md)** across restarts with a snapshot file or a journal.
- **[Cluster](docs/deployment/cluster.md)** several relays over NATS, or [federate](docs/server/federation.md) separate sites.
- **[Console](docs/deployment/console.md)**: a web admin for a relay or router, with clients, values, a live tap and an audit log, behind accounts you set up.

<p align="center">
  <img src="docs/images/console/overview.webp" alt="The CLASP console overview: clients connected, messages in and out a second, values held, and traffic over the last hour" width="860" />
</p>
<p align="center"><em>The console's overview. It also shows clients, the address space, a live signal tap, access, automations, bridges, diagnostics and settings.</em></p>
- **[DefraDB](DEFRA.md)** as a peer-to-peer database behind the relay.

## Performance

Measured on DigitalOcean droplets with CLASP 5.0. Each figure links to the run and its method.

**One relay on a $6 droplet** (1 shared vCPU, 1 GB) holds 25,000 idle clients. With 5,000 clients in rooms of 50 it delivers 49,000 messages a second, p50 5.4 ms and p99 38 ms. One publisher to 1,000 subscribers reaches 100,000 deliveries a second at p99 178 ms. [Results](tools/clasp-bench/results/2026-12-16-a/README.md)

The same droplet then ran 20,501 clients with traffic for 72 hours: every one of 5.08 billion room messages arrived, no client was dropped, and the relay's memory leveled off at 333 MB. [Results](tools/clasp-bench/results/2026-12-16-c/README.md)

**Against other servers** on the same 2 vCPU, 4 GB droplet, with the same load and each server's defaults:

| | CLASP | Centrifugo | Mosquitto | NanoMQ | EMQX |
|---|---|---|---|---|---|
| Fan-out, 100,000/s | 100%, p99 31 ms | 100%, p99 40 ms | 45% | 58% | 26% |
| Rooms, 245,000/s | 100%, p99 0.56 s | 98.9%, p99 5.1 s | 26% | 9% | 4% |
| Fan-in, 25,000/s to one client | 99.95%, p99 16 ms | 100%, p99 51 ms | 100%, p99 13 ms | 59% | 0% |
| Memory per idle client | 13.6 KB | 35.7 KB | 1.0 KB | 13.0 KB | 36.9 KB |

Percentages are messages delivered. CLASP was the only one to deliver everything in fan-out and rooms. In fan-in it lost 0.05%, where Centrifugo and Mosquitto lost nothing, and Mosquitto needs a fourteenth of the memory. [Results](tools/clasp-bench/results/2026-12-18-v2/README.md)

**Five relays over NATS** with 10,000 clients deliver everything, with a p99 of 27 ms between relays ([results](tools/clasp-bench/results/2026-12-18-d4/README.md)). When a relay is killed its clients are back on another with a p99 of 2.4 s ([results](tools/clasp-bench/results/2026-12-16-d/README.md)).

[Capacity and Sizing](docs/deployment/capacity.md) helps you estimate your own.

## Built with CLASP

- **[LumenCanvas Studio](https://lumencanvas.studio)**: projection mapping in the browser.
- **[LATCH](https://latch.design)**: a visual node programming environment for live art, audio-visual pipelines and interactive work.
- **[Doot](https://doot.games)**: live party games for the big screen, played from everyone's phone.
- **[HOPPER](https://hopper.games)**: couch multiplayer games on a TV, with phones as controllers.

Built something with it? Open a pull request to add it here.

## When to use something else

- **You need every message delivered, or redelivered.** CLASP delivers to connected clients and drops what a slow client cannot take. Use Kafka, NATS JetStream or MQTT with QoS 1 or 2.
- **You have very many tiny, mostly idle devices.** An MQTT broker such as Mosquitto uses far less memory.
- **Two programs that already speak OSC** on one network need no server between them.
- **Anything safety critical.** CLASP has no timing guarantee and has not had an independent security audit.

[Limits](docs/concepts/limits.md) has the full list, including what has and has not been tested.

## Upgrading from 4.x

4.x clients work with a 5.0 relay and the other way round, which [`tools/compat`](tools/compat/) checks. A relay started with its 4.5 flags starts, reads them as 4.5 did and logs a warning for each setting to change (one exception: MQTT clients of an authenticated relay now need a token), so read [Upgrading to 5.0](docs/reference/upgrading-to-5.0.md) before you update a server. [CHANGELOG.md](CHANGELOG.md) lists everything.

## Documentation

- [Getting started](docs/getting-started/README.md) and [examples](examples/README.md)
- [Architecture](docs/concepts/architecture.md) and [why CLASP exists](docs/concepts/why-clasp.md)
- Reference: [relay options](docs/reference/relay-cli.md), [command line](docs/reference/clasp-cli.md), [wire protocol](docs/reference/protocol-spec.md), [Rust crates](docs/reference/rust-crates.md)
- [LLM reference](docs/reference/llm-reference.md): the whole API on one page, for a coding assistant
- [CLASP Chat](CHAT.md): an encrypted chat app built on an ordinary relay

## Build from source

You need Rust 1.95 or later (the library crates need 1.89; the CLI and the bridge service need 1.95 for BACnet), and Node.js 22 for the web and desktop apps. Linux also needs `libasound2-dev` and `libudev-dev`.

```bash
git clone https://github.com/lumencanvas/clasp.git
cd clasp
cargo test --workspace

cd deploy/relay
cargo run --release                     # WebSocket and rendezvous only
cargo run --release --features full     # every feature, as in the Docker image
```

See [CONTRIBUTING.md](CONTRIBUTING.md) to send a change and [SECURITY.md](SECURITY.md) to report a vulnerability.

## License

MIT ([LICENSE-MIT](LICENSE-MIT)) or Apache 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), whichever you prefer.

<p align="center">
  Maintained by <a href="https://lumencanvas.studio">LumenCanvas</a>
</p>

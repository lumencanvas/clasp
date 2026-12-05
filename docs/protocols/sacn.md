---
title: sACN Bridge
description: Bridge sACN/E1.31 streaming to CLASP
order: 7
---

# sACN Bridge

Bridge sACN (E1.31 Streaming ACN) to CLASP. sACN is a standard for streaming DMX data over Ethernet using multicast, commonly used in large-scale lighting installations where Art-Net's broadcast model becomes inefficient.

## Quick Start

Start a CLASP router, then the bridge:

```bash
clasp bridge -b sacn -o 'universes=[1,2]' -r ws://localhost:7330
```

The bridge joins the multicast groups for the universes and sends the channel values it receives to the router. You can also add an sACN connection in the Bridge app.

## Address Mapping

sACN universe/channel pairs map to CLASP addresses under the `/sacn` namespace, following the same pattern as Art-Net:

| sACN | CLASP Address | Value Range |
|---|---|---|
| Universe 1, Channel 1 | `/sacn/1/1` | 0-255 |
| Universe 1, Channel 512 | `/sacn/1/512` | 0-255 |
| Universe 10, Channel 100 | `/sacn/10/100` | 0-255 |

- Universes range from 1 to 63999.
- Channels range from 1 to 512 per universe.

In `sender` or `bidirectional` mode, setting `/sacn/1/100` to `128` in CLASP makes the bridge send universe 1 with channel 100 at 128. Floats from 0.0 to 1.0 are scaled to 0 to 255.

```bash
clasp bridge -b sacn -o mode=sender -o 'universes=[1]' -o priority=120
```

## Multicast

sACN uses IP multicast for one-to-many distribution. Each universe has its own group address (`239.255.{universe_high}.{universe_low}`). The bridge joins the groups for its universes on start and leaves them on stop, so switches with IGMP snooping deliver only the universes it asked for. To send to particular receivers instead, turn multicast off and list them:

```bash
clasp bridge -b sacn -o mode=sender -o multicast=false -o 'unicast_destinations=["10.0.0.20"]'
```

## Configuration

| Flag or option | Default | Description |
|---|---|---|
| `-a`, `--addr` | all interfaces | Address to bind |
| `-o mode=` | `receiver` | `receiver`, `sender` or `bidirectional` |
| `-o universes=` | `[1]` | Universes to receive or send |
| `-o priority=` | `100` | Priority of the packets the bridge sends (0 to 200) |
| `-o source_name=` | `CLASP sACN Bridge` | Source name in the packets the bridge sends |
| `-o multicast=` | `true` | Send by multicast |
| `-o unicast_destinations=` | none | Receivers to send to by unicast |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

From Rust, `SacnBridgeConfig` in the `clasp-bridge` crate (`sacn` feature) also sets the namespace, preview data and the sync address.

## sACN vs Art-Net

Both protocols carry DMX data over Ethernet. Choose based on your needs:

| Feature | sACN | Art-Net |
|---|---|---|
| Transport | Multicast (efficient) | Broadcast (simple) |
| Universe limit | 63999 | 32768 |
| Priority system | Yes (per-source) | No |
| Network efficiency | Better at scale | Better for small setups |
| Discovery | Via protocol | Via ArtPoll |

If you are already using Art-Net, see the [Art-Net Bridge](artnet.md). Both bridges can run simultaneously with different namespaces.

## Troubleshooting

**No sACN data received**
- Verify multicast is working on your network: `tcpdump -i en0 multicast and udp port 5568`
- If the machine has several network interfaces, bind the one on the lighting network with `-a`
- Check that network switches support IGMP snooping (or disable it for testing)

**Missing universes**
- Confirm `universes` includes the universes your sACN source is transmitting
- Each universe joins a separate multicast group; some switches limit IGMP group membership

**Priority conflicts**
- sACN supports per-source priority (0-200, higher wins). If another source has higher priority, its values take precedence. Set `-o priority=` to match or exceed the other source.

## Next Steps

- [HTTP Bridge](http.md): REST API access to CLASP state
- [Art-Net Bridge](artnet.md): alternative DMX-over-Ethernet protocol
- [Protocol Bridges Overview](../protocols/README.md)

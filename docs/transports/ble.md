---
title: BLE
description: Bluetooth Low Energy transport for wireless battery-powered devices
order: 7
---

# BLE Transport

BLE (Bluetooth Low Energy) transport carries CLASP frames over Bluetooth wireless connections. It is for battery-powered devices (wearables, wireless sensors, handheld controllers) where power matters more than throughput. Only the central side (the computer that scans and connects) is in `clasp-transport`; CLASP ships no peripheral firmware and no ready-made forwarder.

## How BLE Devices Reach the Relay

BLE is a short-range wireless protocol (~10-100m). It doesn't speak IP, so it can't connect to the relay directly. Instead, a nearby machine acts as an intermediate:

```
                                          The relay only
                                          speaks WS + QUIC
                                                |
ESP32 ──[BLE]──> Laptop running  ──[WebSocket]──> clasp-relay
                 CLASP client                     :7330
                 with BLE transport

Wearable ──[BLE]──> Phone app  ──[WebSocket]──> clasp-relay
                    with CLASP                   :7330
```

A program of yours on the laptop scans for BLE devices with the CLASP GATT service, connects, and writes what it receives to the relay with a CLASP client.

## Feature Flag

BLE is not included in default features:

```bash
cargo build --features ble
```

## GATT Service

The transport looks for these characteristics on the device it connects to:

```
Service:             00007330-0000-1000-8000-00805F9B34FB
TX characteristic:   00007331-0000-1000-8000-00805F9B34FB   (central writes)
RX characteristic:   00007332-0000-1000-8000-00805F9B34FB   (device notifies)
```

Your firmware has to advertise the service and offer both characteristics.

## Rust Transport API (central)

```rust
use clasp_transport::{BleConfig, BleTransport, TransportEvent, TransportReceiver, TransportSender};

let ble = BleTransport::with_config(BleConfig {
    device_name_filter: Some("CLASP Sensor".into()),
    ..Default::default()
}).await?;

let devices = ble.scan().await?;                       // scans for 5 seconds by default
let device = devices.iter().find(|d| d.has_clasp_service).expect("no CLASP device");
let (sender, mut receiver) = ble.connect(device).await?;

sender.send(bytes).await?;
while let Some(TransportEvent::Data(chunk)) = receiver.recv().await {
    // one BLE notification
}
```

`connect` can be called for several devices; each has its own sender and receiver.

By default writes are sent without a response (`write_without_response: true`), so the device does not confirm them.

## Message Size

One `send` is one BLE write, and one notification is one `Data` event. **The transport does not fragment or reassemble.** A message has to fit the negotiated MTU (20 to 512 bytes); split larger ones yourself.

## Power Consumption

| Mode | Typical Current |
|------|-----------------|
| Advertising (waiting for connection) | 10-20 mA |
| Connected, idle | 1-5 mA |
| Transmitting | 10-30 mA |
| Deep sleep | 1-10 uA |

To save power, ask for a longer connection interval and some peripheral latency in your firmware; for low-latency control, a short one. The transport has no setting for either.

## Troubleshooting

**Device not found during scan**: Check that the peripheral is advertising. Verify the service UUID matches. Check Bluetooth permissions on the scanning device. Try power cycling Bluetooth.

**Connection drops frequently**: Stay within range (~10-100m depending on environment). Reduce the connection interval. Check for 2.4GHz interference (WiFi, microwaves). Verify power supply is stable on the peripheral.

**Slow data transfer**: Negotiate a larger MTU (reduces fragmentation overhead). Reduce the connection interval. Use notifications instead of indications (notifications don't wait for acknowledgment).

**Can't connect from Linux**: Install `bluez` and ensure the `bluetooth` service is running. Your user may need to be in the `bluetooth` group.

## See Also

- [Serial Transport](serial.md): wired alternative for microcontrollers
- [Core Concepts: Transports](../core/transports.md): how transports fit into CLASP

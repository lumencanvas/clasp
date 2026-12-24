---
title: Serial
description: UART/USB serial transport for microcontrollers and hardware devices
order: 6
---

# Serial Transport

Serial transport carries bytes over UART, RS-232 and USB-serial connections, for hardware without a network. The relay does not open serial ports: a program on the computer the device is plugged into forwards to it. A microcontroller with WiFi or Ethernet can connect to the relay directly instead.

## How Serial Devices Reach the Relay

Serial is a point-to-point connection between two devices: it doesn't go over a network. To connect a serial device to the CLASP relay, you need an intermediate machine:

```
Arduino ──[USB/Serial]──> Raspberry Pi ──[WebSocket]──> clasp-relay
                          running CLASP                  :7330
                          client with
                          serial transport
```

The Raspberry Pi (or any computer) runs a program of yours that opens the serial port, reads what the Arduino sends, and writes it to the relay with a CLASP client. CLASP ships no ready-made serial forwarder.

## Feature Flag

Serial is not included in default features:

```bash
cargo build --features serial
```

## Rust Transport API

```rust
use clasp_transport::{SerialConfig, SerialTransport, TransportEvent, TransportReceiver, TransportSender};

let config = SerialConfig { baud_rate: 115200, ..Default::default() };
let (sender, mut receiver) = SerialTransport::connect_with_config("/dev/ttyUSB0", config).await?;

sender.send(bytes).await?;
while let Some(TransportEvent::Data(chunk)) = receiver.recv().await {
    // append to a buffer and take complete messages out of it
}
```

`SerialTransport::list_ports()` lists the ports. Only `baud_rate` is applied when the port opens; the other fields of `SerialConfig` (data bits, stop bits, parity, flow control) are not, so the port uses its defaults (8N1, no flow control).

## Frame Delimiting

Serial is a raw byte stream with no message boundaries, and **this transport does not add any**. A read returns whatever bytes have arrived, which can be part of a frame or several frames. Both ends have to agree on how messages are separated: a line per reading is enough for most sensors; for binary frames use a framing such as SLIP or COBS.

## Common Baud Rates

| Rate | Typical Use |
|------|-------------|
| 9600 | Legacy devices, long cable runs |
| 115200 | Common default for most microcontrollers |
| 250000 | DMX protocol (special case) |
| 921600 | High-speed USB-serial |
| 1000000+ | USB-serial adapters with fast MCUs |

## Example: one reading per line

The device prints a number per line:

```cpp
void setup() { Serial.begin(115200); }

void loop() {
    Serial.println(analogRead(A0));
    delay(100);
}
```

The computer forwards each line to the relay:

```javascript
import { createInterface } from 'node:readline'
import { SerialPort } from 'serialport'
import { ClaspBuilder } from '@clasp-to/core'

const client = await new ClaspBuilder('ws://localhost:7330').withName('serial').connect()
const port = new SerialPort({ path: '/dev/ttyUSB0', baudRate: 115200 })

for await (const line of createInterface({ input: port })) {
  client.set('/sensor/level', Number(line))
}
```

## Finding Serial Ports

### Linux
```bash
ls /dev/ttyUSB* /dev/ttyACM*
# Permissions: sudo usermod -a -G dialout $USER
```

### macOS
```bash
ls /dev/tty.usb* /dev/cu.usb*
```

### Windows
Ports are `COM1`, `COM2`, etc. Check Device Manager.

## Troubleshooting

**No communication**: Check port name, baud rate, and permissions. On Linux, your user needs to be in the `dialout` group. Verify TX/RX wiring isn't swapped.

**Garbled data**: Baud rate mismatch between the two devices. Both sides must use the same baud rate, with 8 data bits, no parity and 1 stop bit.

**Buffer overflow / lost data**: Reduce the message rate or raise the baud rate.

**Port busy**: Another process has the serial port open. Only one process can use a serial port at a time.

## See Also

- [BLE Transport](ble.md): wireless alternative for microcontrollers
- [Core Concepts: Transports](../core/transports.md): how transports fit into CLASP

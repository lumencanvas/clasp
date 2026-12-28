# melsec

Mitsubishi MELSEC PLCs over the MC protocol (SLMP), in Rust: an async client, device addresses as GX Works writes them, and a small PLC in memory to test against.

The MC protocol is how GX Works, HMIs and most third-party tools read and write a MELSEC CPU by device. This crate speaks it to Q, L, iQ-R and iQ-F (FX5) CPUs and their Ethernet modules:

- 3E and 4E frames (4E carries a serial number, so an answer is matched to its request)
- binary and ASCII codes
- TCP and UDP
- batch reads and writes of words and bits, split into several requests when they are longer than one takes (960 words, 7168 bits)
- the Q form of device access, and the iQ-R form (four-byte device numbers, `RD`)
- the CPU's model name
- end codes in words: `the PLC refused the request (end code 0xC056): the request runs past the device's last point`

```rust
use melsec::{Address, Client, Device, Options, Series};

let mut plc = Client::connect("192.168.3.39:5000", Options::default()).await?;

// Three data registers from D100.
let words = plc.read_words(Device::D, 100, 3).await?;

// A 32-bit value is two words, the low one first.
let raw = plc.read_words(Device::D, 200, 2).await?;
let total = u32::from(raw[0]) | u32::from(raw[1]) << 16;

// Bits.
plc.write_bits(Device::M, 10, &[true]).await?;
let inputs = plc.read_bits(Device::X, 0x20, 16).await?;

// By the address a PLC programmer writes.
let at = Address::parse("ZR1200", Series::Q).unwrap();
let value = plc.read_words(at.device, at.number, 1).await?;
```

## Setting up the PLC

The client's options must match a port the PLC opens for MC protocol:

| PLC | Where |
|---|---|
| iQ-R, iQ-F | GX Works3, Module Parameter, Ethernet Port, External Device Configuration: add an "SLMP Connection Module" with a port number |
| Q, L built-in Ethernet | GX Works2, PLC Parameter, Built-in Ethernet Port Setting, Open Setting: protocol TCP or UDP, open system "MC Protocol", a port |
| QJ71E71 module | GX Works2, Network Parameter, Open Setting, as above |

Set the communication data code (binary or ASCII) there too, and match it with `Options::code`: a PLC set for the other code does not answer at all, so the client times out. On a Q or L CPU, writes also need "Enable online change" in the same settings.

## Options

| Field | Default | |
|---|---|---|
| `transport` | `Tcp` | `Udp` sends each request in one datagram; with 4E, a late answer to an earlier request is passed over |
| `frame` | `E3` | `E4` adds a serial number |
| `code` | `Binary` | `Ascii` |
| `series` | `Q` | `IqR` for the iQ-R form of device access; `IqF` numbers X and Y in octal, as GX Works3 does on an FX5 |
| `target` | network 0, station 0xFF, module I/O 0x03FF | another station, through the module the request arrives at |
| `timeout` | 3 s | for connecting and each request; the PLC is told to give up in half of it, so its own end code comes back first |

## Devices

| Bits | Words |
|---|---|
| `X`, `Y`, `DX`, `DY` (hex; octal X and Y on an iQ-F) | `D`, `SD`, `R`, `ZR`, `Z` |
| `M`, `L`, `F`, `V`, `S`, `SM` | `W`, `SW` (hex) |
| `B`, `SB` (hex) | `TN`, `STN`, `CN` (current values) |
| `TS`, `TC`, `STS`, `STC`, `CS`, `CC` | `RD` (iQ-R form only) |

A bit device can also be read and written as words, sixteen points to a word with the lowest in bit 0. A bit of a word is written `D100.F` in `Address`; the client reads and writes whole words, so setting one bit is a read, then a write.

Long timers and counters (`LTN`, `LCN`) and the long index register `LZ` are not in this version.

## Testing

With the `server` feature, `melsec::server::Server` is a PLC in memory that answers 3E and 4E frames, binary and ASCII, over TCP and UDP on one port:

```rust
use melsec::{server::Server, Device, Series};
let plc = Server::bind("127.0.0.1:0", Series::Q).await.unwrap();
plc.set_words(Device::D, 100, &[1, 2, 3]);
```

`cargo run -p melsec --features server --example plc -- 127.0.0.1:5000` serves one with a counter in D0, a wave in D10 as a float, and M0 on.

The test suite runs the client against it in every frame, code and transport, and the in-memory PLC has answered [pymcprotocol](https://github.com/senrust/pymcprotocol) in all four frame and code pairs. ASCII device numbers are written in each device's own notation (decimal for `D` and `M`, hex for `X`, `Y`, `B` and `W`), as other implementations tested against real CPUs do; ASCII on a real CPU has not been tried with this crate.

## License

MIT OR Apache-2.0. Part of [CLASP](https://github.com/lumencanvas/clasp),
whose `clasp-industrial` crate uses it to bring MELSEC devices into a CLASP router.

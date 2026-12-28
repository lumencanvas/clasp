# fins

Omron PLCs over FINS, in Rust: an async client for FINS/UDP and FINS/TCP, memory area addresses as CX-Programmer writes them, and a small PLC in memory to test against.

FINS is how CX-Programmer, Sysmac Studio, HMIs and most third-party tools read and write an Omron CPU's memory. This crate speaks it to CS1, CJ1, CJ2, CP1, CP2, NJ and NX CPUs through their Ethernet ports:

- FINS/UDP and FINS/TCP (the PLC hands out node numbers over TCP)
- memory area reads and writes of words and bits, split into several requests when they are longer than one takes (999 to read, 996 to write)
- CIO, work, holding, auxiliary, data memory, extended data memory banks 0 to C, timers and counters (present values and completion flags)
- the CPU's model and version (controller data read)
- end codes in words: `the PLC refused the request (end code 0x1103): the address is past the end of the area`

```rust
use fins::{Address, Area, Client, Options, Transport};

let mut plc = Client::connect("192.168.250.1:9600", Options::default()).await?;

// Three words from D100.
let words = plc.read_words(Area::Dm, 100, 3).await?;

// A 32-bit value is two words, the low one first.
let raw = plc.read_words(Area::Dm, 200, 2).await?;
let total = u32::from(raw[0]) | u32::from(raw[1]) << 16;

// Bits: W10.03, then sixteen bits from CIO 0.00.
plc.write_bits(Area::Work, 10, 3, &[true]).await?;
let inputs = plc.read_bits(Area::Cio, 0, 0, 16).await?;

// Timer 5's present value and its completion flag.
let pv = plc.read_words(Area::Timer, 5, 1).await?;
let done = plc.read_bits(Area::Timer, 5, 0, 1).await?;

// By the address a PLC programmer writes.
let at = Address::parse("E0_1200").unwrap();
let value = plc.read_words(at.area, at.word, 1).await?;

// Over FINS/TCP.
let tcp = Options { transport: Transport::Tcp, ..Options::default() };
let mut plc = Client::connect("192.168.250.1:9600", tcp).await?;
```

## Node numbers

Every FINS frame says which node sends it and which receives it. Over FINS/TCP the PLC gives this computer a node number when it connects, and says its own. Over FINS/UDP the client takes the last number of the PLC's IP address as the PLC's node, and the last number of its own address as its node, as an Omron port set for automatic address conversion (the default) expects. A PLC whose node number is set apart from its address needs `Options::node`, and a frame to the wrong node goes unanswered, so it shows as a timeout.

## Options

| Field | Default | |
|---|---|---|
| `transport` | `Udp` | `Tcp` for FINS/TCP, which the port must have turned on |
| `network` | 0 | the PLC's FINS network, for one reached through another |
| `node` | from TCP, or the PLC's IP address | the PLC's node number |
| `unit` | 0 | the unit in the PLC: 0 for the CPU |
| `local_node` | from TCP, or this computer's IP address | this computer's node number |
| `timeout` | 3 s | for connecting and each request |

## Addresses

| Written | Area |
|---|---|
| `0.01`, `CIO100` | CIO, words 0 to 6143 |
| `W10`, `W10.03` | work area |
| `H5`, `H5.15` | holding area |
| `A448` | auxiliary area (words below A448 are read only) |
| `D100`, `DM100`, `D100.05` | data memory |
| `E0_100`, `EC_5` | extended data memory, by bank (hex) |
| `E100` | extended data memory, the current bank (words only) |
| `T5`, `TIM5`, `C3`, `CNT3` | timers and counters |

Every area but the current extended bank has bit access, so writing one bit of a word is one request and leaves the other fifteen alone.

## Testing

With the `server` feature, `fins::server::Server` is a PLC in memory that answers FINS/UDP and FINS/TCP on one port:

```rust
use fins::{server::Server, Area};
let plc = Server::bind("127.0.0.1:0").await.unwrap();
plc.set_words(Area::Dm, 100, &[1, 2, 3]);
```

`cargo run -p fins --features server --example plc -- 127.0.0.1:9600` serves one with a counter in D0, a wave in D10 as a float, and W0.00 on.

The test suite runs the client against it over both transports, and the in-memory PLC has answered the Python [fins](https://pypi.org/project/fins/) package's reads, writes and CPU unit data read over both. This crate has not been run against a real CPU yet.

## License

MIT OR Apache-2.0. Part of [CLASP](https://github.com/lumencanvas/clasp),
whose `clasp-industrial` crate uses it to bring Omron devices into a CLASP router.

# s7comm

Siemens S7 PLCs over S7comm, the protocol behind PUT/GET, in async Rust.

S7comm is how STEP 7, TIA Portal, HMIs and most third-party tools read and
write an S7-300, S7-400, S7-1200 or S7-1500 by address: inputs, outputs,
flags, data blocks, timers and counters. It runs on TCP port 102 inside ISO
transport (RFC 1006 and ISO 8073), which this crate speaks too. There is no
C library underneath and nothing to install.

```toml
[dependencies]
s7comm = "0.1"
```

```rust
use s7comm::{Address, Area, Client, Options};

// An S7-1200 or S7-1500 is rack 0, slot 1; an S7-300 is slot 2.
let mut plc = Client::connect(("192.168.0.10", s7comm::PORT), Options::rack_slot(0, 1)).await?;

// DB1.DBD4, a REAL.
let bytes = plc.read_area(Area::DataBlock(1), 4, 4).await?;
let speed = f32::from_be_bytes(bytes.try_into().unwrap());

// M10.3, alone: the rest of the byte is left as it is.
plc.write_bit(Area::Flags, 10, 3, true).await?;

// By the address a PLC programmer writes.
let at = Address::parse("DB1.DBW8")?;
let setpoint = plc.read_area(at.area, at.start, at.size.bytes()).await?;
```

Values are big endian, as S7 CPUs hold them.

## Several items at once

`Client::read` and `Client::write` take many items and send them in as few
requests as the PDU allows (up to 20 items in each). Each item comes back
with its own result, so a missing data block fails only its own item:

```rust
use s7comm::Read;

let answers = plc.read(&[
    Read { area: Area::DataBlock(1), start: 0, len: 16 },
    Read { area: Area::Flags, start: 0, len: 4 },
    Read { area: Area::Inputs, start: 0, len: 2 },
]).await?;
for answer in answers {
    match answer {
        Ok(bytes) => println!("{bytes:?}"),
        Err(refused) => println!("{refused}"),
    }
}
```

An item bigger than one request (a whole data block, say) is read in pieces
and put back together. An item that fits in a request always goes whole, so
a value is never read half before and half after a change. A write cut into
pieces does not land all at once.

## Addresses

`Address::parse` takes what STEP 7 and TIA Portal write, with English or
German letters and an optional leading `%`:

| Address | What it is |
|---|---|
| `DB1.DBX0.3` | Bit 3 of byte 0 of data block 1 |
| `DB1.DBB2`, `DB1.DBW4`, `DB1.DBD8` | A byte, word or double word of data block 1 |
| `M0.1`, `MB10`, `MW10`, `MD20` | Flags (markers) |
| `I0.0`, `IB2`, `IW2`, `ID4` (or `E0.0`, `EB2` and so on) | Inputs |
| `Q0.0`, `QB2`, `QW2`, `QD4` (or `A0.0`, `AB2` and so on) | Outputs |
| `PIW256`, `PQW256` (or `PEW`, `PAW`) | Peripheral inputs (only read) and outputs (only written) |
| `T5`, `C3` (or `Z3`) | A timer or counter |

## Setting up the PLC

An S7-1200 or S7-1500 refuses S7comm until it is allowed, in TIA Portal:

1. In the CPU's properties, under **Protection & Security**, **Connection
   mechanisms**, tick **Permit access with PUT/GET communication from remote
   partner**. Without it, every request is refused with error `0x8104`.
2. In each data block read this way, untick **Optimized block access** in
   its attributes. An optimized block has no fixed offsets, and a read of
   it is refused as out of range.

Then download the hardware configuration and the blocks. An S7-300 or S7-400
needs nothing.

The rack and slot name the CPU:

| PLC | Rack | Slot |
|---|---|---|
| S7-1200, S7-1500 | 0 | 1 |
| S7-300 | 0 | 2 |
| S7-400 | as configured (often 0, 3) | |

A LOGO! or S7-200 takes TSAPs instead: `Options::tsaps(0x0100, 0x0200)` for a
LOGO! whose server connection uses those TSAPs, as set in LOGO!Soft.

## Errors

Every error says what went wrong in words a PLC programmer knows, and what
to change when it is a setting: the rack and slot when the PLC will not
connect, PUT/GET when it refuses the request, optimized access when a data
block is out of range. After a timeout or a dropped link, the connection is
done (`Error::Closed`): connect again.

## A PLC in memory

The `server` feature adds a small S7 PLC to test against: inputs, outputs,
flags, data blocks, timers and counters, answering reads and writes as a CPU
with PUT/GET permitted does, or playing one at a given rack and slot, or one
with PUT/GET not permitted.

```rust
use s7comm::server::{Memory, Server};

let memory = Memory::new();
memory.add_db(1, 256);
let server = Server::bind("127.0.0.1:1102", memory.clone()).await?;
tokio::spawn(server.run());

memory.write(Area::DataBlock(1), 0, &42u16.to_be_bytes()).unwrap();
```

## What it does not do

- S7CommPlus, the encrypted protocol TIA Portal itself uses with an S7-1200
  or S7-1500, and with it symbolic access to optimized blocks.
- Block upload and download, starting and stopping the CPU, and other
  programming functions.

## License

MIT OR Apache-2.0. Part of [CLASP](https://github.com/lumencanvas/clasp),
whose `clasp-industrial` crate uses it to bring S7 tags into a CLASP router.

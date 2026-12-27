# enip

EtherNet/IP for Allen-Bradley Logix controllers, in async Rust: read and
write ControlLogix, CompactLogix, GuardLogix and Micro800 tags by name, and
list a controller's tags and the structures they are made of.

EtherNet/IP carries CIP over TCP port 44818. This crate speaks its explicit
messages and the Logix services on tags. There is no C library underneath
and nothing to install.

```toml
[dependencies]
enip = "0.1"
```

```rust
use enip::{Client, Options, Value};

// A CompactLogix is slot 0 behind its own Ethernet port; a ControlLogix
// CPU is in the slot it sits in.
let mut plc = Client::connect(("192.168.1.20", enip::PORT), Options::slot(0)).await?;

let speed = plc.read("Line1.Speed").await?;
plc.write("Setpoint", &Value::Real(42.5)).await?;

// Bit 3 of a DINT, alone: the other bits are left as they are.
plc.write("Flags.3", &Value::Bool(true)).await?;
```

## Connecting

`Options::slot(n)` reaches the controller over the backplane from the
Ethernet module the session is with: slot 0 for a CompactLogix, the CPU's
slot for a ControlLogix. `Options::direct()` is for a Micro800, which takes
no route. Any other route is written as port and link pairs, as RSLinx
writes them: `Route::parse("1,2,2,10.0.0.9,1,0")` goes to the module in slot
2, out of its Ethernet port to 10.0.0.9, and to slot 0 there.

Requests go over a CIP connection, as an HMI's do: Large Forward Open
(messages of 4002 bytes), else Forward Open (504) for a controller without
it, else unconnected messages for a controller that takes no connection or
has none free. `Messaging::Unconnected` asks for unconnected messages
from the start. A connection idle for a minute is opened again before it is
used, well inside the controller's timeout.

Connecting reads the controller's identity (`Client::identity`), such as
`1769-L33ER/A LOGIX5333ER`, which also proves the route: a wrong slot fails
the connect, not each read after it.

## Tag names

| Name | What it is |
|---|---|
| `Speed` | A controller tag |
| `Motor.Amps` | A member of a structure (a UDT, a timer's `.ACC`) |
| `Recipes[3]`, `Grid[1,2]` | An element of an array, of up to three dimensions |
| `Program:MainProgram.Step` | A program's tag |
| `Local:1:I.Data` | A module's tag |
| `Flags.3` | Bit 3 of the integer `Flags` |

Names are checked before anything is sent; `TagPath::parse` makes one to use
again.

## Values

| Logix | `Value` |
|---|---|
| BOOL | `Bool` |
| SINT, INT, DINT, LINT | `Sint`, `Int`, `Dint`, `Lint` |
| USINT, UINT, UDINT, ULINT | `Usint`, `Uint`, `Udint`, `Ulint` |
| REAL, LREAL | `Real`, `Lreal` |
| A structure (STRING, a UDT, a timer) | `Struct { handle, data }` |

A write must be of the tag's own type: the controller refuses any other
(`0xFF 0x2107`). A STRING is a structure of a DINT length and 82
characters; `Value::as_string` reads one and `Value::string` makes one,
for STRING and for string types made like it with other lengths. Characters
are Latin-1, as Studio 5000 shows them.

A bit of an integer is read with the integer and written with Read Modify
Write, so nothing else in the integer changes. A value too big for one
message is read, and written, in fragments.

## Many tags at once

`read_many` packs reads into Multiple Service Packets as big as the
connection takes, and gives each tag its own answer, in order: a missing tag
fails only itself.

```rust
use enip::TagPath;

let tags: Vec<TagPath> = ["Speed", "Count", "Program:Main.Step"]
    .iter()
    .map(|n| TagPath::parse(n))
    .collect::<Result<_, _>>()?;
for (tag, value) in tags.iter().zip(plc.read_many(&tags).await?) {
    match value {
        Ok(value) => println!("{tag} = {value:?}"),
        Err(refused) => println!("{tag}: {refused}"),
    }
}
```

Each tag's size is learned from its first read, so later batches are packed
tight. A batch whose answers would not fit one message is read in halves; a
tag too big for any batch is read on its own. A controller without Multiple
Service Packet is read one tag at a time.

## The tag list

```rust
for tag in plc.tags().await? {
    if let Some(program) = tag.program() {
        for inner in plc.program_tags(program).await? {
            println!("{} {}", inner.name, inner.ty);
        }
    } else if let Some(template) = tag.ty.template() {
        let udt = plc.template(template).await?;
        println!("{}: a {} of {} members", tag.name, udt.name, udt.members.len());
    } else {
        println!("{} {} {:?}", tag.name, tag.ty, tag.dims);
    }
}
```

The controller's own system tags are left out. A template gives a
structure's members with their types, offsets, array lengths and, for a
BOOL, its bit; `Member::hidden` marks the bytes Logix packs BOOLs into, and
`Template::string_capacity` tells a string type from other structures.

## Errors

Every error says what went wrong in words a controls engineer knows, and
what to change when it is a setting: the slot when the route fails, External
Access when a tag refuses writes, the tag's name when it does not exist.
`Error::status` gives the CIP status of a refusal. A refusal leaves the
session working; after a timeout or a dropped link
(`Error::is_link`), every later call returns `Error::Closed`: connect
again.

Any other CIP request can be sent with `Client::request`, which gives back
the reply's status and data.

## A controller in memory

The `server` feature adds a small Logix controller to test against: tags of
the atomic types, strings, arrays, UDTs (with BOOLs packed as Logix packs
them), program tags and read-only tags, answering every service this crate
sends, and its tag list and templates. It can play a controller in another
slot, one without Large Forward Open, one that takes no connections, one
without Multiple Service Packet, or a Micro800.

```rust
use enip::server::{Controller, Server, Udt};
use enip::{Type, Value};

let plc = Controller::new();
plc.add("Speed", Value::Real(0.0)).unwrap();
plc.add_string("Recipe", "Line 1").unwrap();
let motor = Udt::new("Motor").member("Amps", Type::Real).member("Running", Type::Bool);
plc.add_udt("Pump", &motor).unwrap();
let server = Server::bind("127.0.0.1:44818", plc.clone()).await?;
tokio::spawn(server.run());

plc.set("Pump.Amps", Value::Real(3.5)).unwrap();
```

## What it does not do

- Implicit (class 1) messaging: the cyclic I/O of scanners and adapters.
- PLC-5, SLC 500 and MicroLogix, which speak PCCC.
- BOOL arrays, and writing many elements of an array in one request
  (`read_elements` reads them).
- CIP Security.

Version 0.1 is tested against its own controller in memory, which follows
Rockwell's Logix 5000 Data Access manual (1756-PM020). It has not yet been
run against a physical controller.

## License

MIT OR Apache-2.0. Part of [CLASP](https://github.com/lumencanvas/clasp),
whose `clasp-industrial` crate uses it to bring Logix tags into a CLASP
router.

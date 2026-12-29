---
title: OPC UA Gateway
description: Read and write an OPC UA server's nodes as CLASP params, and serve CLASP params as an OPC UA server
order: 14
---

# OPC UA Gateway

Read an OPC UA server's nodes as CLASP params, and write the ones you allow. Most PLCs made in the last decade serve OPC UA, as do SCADA systems and gateway products such as Kepware and Ignition. How points, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to OPC UA.

The gateway is an OPC UA client. The other way round, the `opcua-server` bridge is an OPC UA server whose variables are the router's params, for SCADA, HMIs and historians to read, subscribe to and write: see [Serving the Router](#serving-the-router). Both run on [async-opcua](https://crates.io/crates/async-opcua), in pure Rust, with no OpenSSL to install.

## Quick Start

Put the points in a file, each source a node id:

```json
[
  { "name": "temp", "source": "ns=2;s=Line1.Temp", "unit": "C" },
  { "name": "running", "source": "ns=2;s=Line1.Running" },
  { "name": "setpoint", "source": "ns=2;s=Line1.SP", "access": "readwrite", "range": [0, 1500] }
]
```

Then start the gateway with the server's endpoint and the file:

```bash
clasp bridge -b opcua -a opc.tcp://10.0.0.7:4840 -o namespace=/plant/line1 -o points=@points.json
```

`/plant/line1/temp`, `/plant/line1/running` and `/plant/line1/setpoint` appear on the router, and `/plant/line1/_status` says whether the server answers. The gateway only reads until it is given `-o writes=true`.

To try it without a PLC, run the simulator from the repository; it listens on port 4841 and its nodes are in the namespace `urn:clasp:sim`:

```bash
cargo run -p clasp-industrial --example opcua_sim
clasp bridge -b opcua -a 127.0.0.1:4841 -o 'points=[{"name":"temp","source":"nsu=urn:clasp:sim;s=Temp"}]'
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **OPC UA**), or in its bridges file:

```json
{ "id": "line1", "protocol": "opcua", "addr": "opc.tcp://10.0.0.7:4840", "options": { "namespace": "/plant/line1", "points": [ { "name": "temp", "source": "ns=2;s=Line1.Temp" } ] } }
```

## The Endpoint

The address is the server's endpoint URL, `opc.tcp://host:port/path`, with the path if the server has one. `opc.tcp://` and port 4840 are added when left out, so `10.0.0.7` is `opc.tcp://10.0.0.7:4840`.

A server often names itself by a host name the gateway cannot resolve. The gateway asks the server for its endpoints, picks the one with the security asked for, and connects to it on the host and port it was given.

## Sources

A source is a node id, as OPC UA tools write them:

| Source | Node |
|---|---|
| `ns=2;s=Line1.Temp` | A string id in namespace 2 |
| `ns=3;i=1001` | A numeric id in namespace 3 |
| `i=2258` | A numeric id in namespace 0 (here the server's current time) |
| `ns=4;g=72962b91-fa75-4ae6-8d28-b404dc7daf63` | A GUID id |
| `ns=1;b=M/RbKBsRVkePCePcx24oRA==` | An opaque id, base64 |
| `nsu=urn:plant:line1;s=Temp` | A string id in the namespace with this URI |

A namespace number can change when the server's configuration does. Naming the namespace by its URI (`nsu=`) stays right: the gateway looks the number up each time it connects.

## Finding Points

The gateway can look through the server for you, so there is no need to copy node ids out of another tool.

On the console's **Bridges** page, give the server's URL (and its security, if it needs any), then **Browse the server** above the points table. It shows the folders and objects to open and the variables in each, with each variable's type, its value now, its unit and range when the server gives them (an AnalogItem's EngineeringUnits and EURange), and whether it can be written. Pick variables and **Add points**: each becomes a read only point named after the node, with that unit and range, its source by namespace URI. Make one readwrite in the table to write to it. A variable already among the points is marked.

From the command line, `--browse` prints what is under a node instead of running the gateway, and never connects to the router:

```bash
clasp bridge -b opcua -a 10.0.0.7 --browse
clasp bridge -b opcua -a 10.0.0.7 --browse 'nsu=urn:plant;s=Line1'
clasp bridge -b opcua -a 10.0.0.7 --browse 'nsu=urn:plant;s=Line1' --as-csv > points.csv
clasp bridge -b opcua -a 10.0.0.7 -o namespace=/plant/line1 -o points_csv=@points.csv
```

`--as-csv` prints the variables there as a points CSV, ready to edit and pass back with `points_csv`. Both look with the same settings the gateway would run with, so a wrong address, password or certificate shows here first.

## Values and Types

A point needs no `type`: the server says what each value is, and the gateway keeps it.

| OPC UA | CLASP |
|---|---|
| Boolean | bool |
| SByte, Byte, Int16, UInt16, Int32, UInt32, Int64 | int |
| UInt64 | int, or a float above the largest int |
| Float | float, as its shortest decimal (22.1, not 22.100000381469727) |
| Double | float |
| String, LocalizedText (its text), QualifiedName (its name) | string |
| DateTime | string, RFC 3339 |
| ByteString | bytes |
| Guid, NodeId, StatusCode | string |
| An array of any of these | array |

A structure (an ExtensionObject) is not carried yet: its point is bad with a reason that says so.

A `type` given on a point is announced with it, and used for a write if the server never says the node's type. `order` is refused, since there are no registers, and so are the BCD types. `scale`, `deadband`, `unit` and `range` work as on any gateway.

## Subscriptions, Not Polling

The gateway reads nothing on a timer. Each poll group becomes one subscription, at the group's interval, and the server sends a point's value when it changes, at most once an interval. `interval_ms` (1000) and `groups` set the intervals as on any gateway; a server has a fastest interval of its own (100 ms is common).

A point's `deadband` is kept by the server too: the gateway asks it to send only changes at least that big (in the node's own units, the point's `scale` undone), so small changes do not cross the network at all. A server that keeps no deadband for a node is asked again without one, and the gateway keeps it.

`_status` counts no polls for an OPC UA gateway; its `state` and `error` are what say whether it hears the server. The gateway also checks the connection every 5 seconds and gives it up after three checks fail, so a server that stops answering without closing the connection is noticed within about half a minute.

## Quality

Every OPC UA value carries a status. A good one is a good point. An uncertain one, such as `UncertainLastUsableValue`, still sends the value, and puts the status name in `<namespace>/_quality/<point>`, so a client can show that the value may be stale. A bad one, such as `BadNodeIdUnknown` for a node the server does not have, marks the point bad with the status name.

## Writes

Writes follow the [rules every gateway keeps](industrial.md#writes). A write goes as the node's own data type, read from the server when the gateway connects: a float set on a UInt16 node is sent as a UInt16, and refused if it does not fit one. For a node typed loosely (Number, or an enumeration of the server's own), the type of the last value seen is used.

The server has the last word: a node it does not let you write is refused with its status, such as `BadNotWritable` or `BadUserAccessDenied`, in `_status.last_write.why`, and the value it holds is put back.

## Security

| Option | Default | Meaning |
|---|---|---|
| `security_policy` | `None` | `None`, `Basic256Sha256`, `Aes128Sha256RsaOaep` or `Aes256Sha256RsaPss` |
| `security_mode` | `SignAndEncrypt` with a policy, else `None` | `Sign` or `SignAndEncrypt` |
| `username`, `password` | anonymous | Sign in as a user. On an endpoint without security, the server's token policy decides whether the password is encrypted; use a security policy where that matters. |
| `pki_dir` | `pki/opcua` | Where the gateway keeps its own certificate and the servers' |
| `trust` | `first` | Which server certificates are trusted: `first`, `listed` or `any` |

With a security policy, or a password, the gateway makes a certificate of its own in `pki_dir` the first time (`own/cert.der` and `private/private.pem`), and keeps it. Many servers refuse a new client's certificate until someone trusts it on the server: look for it in the server's rejected list after the first try, and move it to trusted.

The gateway checks the server's certificate as `trust` says:

- `first`: the certificate a server shows the first time is trusted, and kept in `pki_dir/pinned/`, named after the endpoint. A different certificate on that endpoint later is refused, and `_status` says so, until that file is deleted. This is how SSH treats host keys, and it suits a server you put on the network yourself.
- `listed`: only certificates in `pki_dir/trusted/certs/` are trusted. One that is not there is saved to `pki_dir/rejected/certs/` and refused; `_status` says to check it and move it across. This is how most OPC UA clients work.
- `any`: every certificate is trusted. For a bench, never for a plant.

Without a security policy and without a password the gateway needs no certificate, and writes nothing to disk.

A relay that runs OPC UA gateways keeps their certificates relative to the folder it runs in, unless `pki_dir` says otherwise; the console's Bridges page shows where.

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/opcua` | Where the points live |
| `interval_ms` | 1000 | The default subscription's interval |
| `groups` | none | More intervals, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the server |
| `timeout_ms` | 5000 | How long a request may take, 100 to 120000 |
| `security_policy`, `security_mode`, `username`, `password`, `pki_dir`, `trust` | | See [Security](#security) |

## When Something Is Wrong

- **`_status` says `down` with `could not reach` or `did not answer`**: the gateway cannot reach the server. Check the endpoint's host and port, and that a firewall lets port 4840 (or the server's) through.
- **`the server has no endpoint for ...`**: the server does not offer the security asked for. The message lists what it does offer; set `security_policy` and `security_mode` to one of those.
- **`the server refused the user name or password`**: check them, and that the server allows that user on this endpoint.
- **`BadSecurityChecksFailed` or `BadCertificateUntrusted`**: one side does not trust the other's certificate. Trust the gateway's certificate on the server, or with `trust: listed` move the server's into `pki_dir/trusted/certs/`.
- **`the server's certificate changed since it was first trusted`**: the server has a new certificate, or another machine answers on its address. If the change is expected, delete the pinned file the message names.
- **A point is bad with `BadNodeIdUnknown`**: the server has no such node. Check the id and its namespace in a browse tool; prefer `nsu=` to a namespace number.
- **`the server has no namespace ...`**: the URI after `nsu=` is not one the server lists. Check its spelling against the server's namespace array.
- **Something else**: the gateway keeps the OPC UA library's own log quiet, since what it says comes back as a status. Run with `RUST_LOG=info,opcua=debug` (or any `RUST_LOG` naming `opcua`) to hear it.

## Serving the Router

The `opcua-server` bridge serves every param under its namespace as an OPC UA variable, so an OPC UA client sees the router's values as one server's nodes:

```bash
clasp bridge -b opcua-server -a :4840 -o namespace=/plant
```

`/plant/line1/temp` is then the variable `nsu=urn:clasp;s=/plant/line1/temp`, in the folder `line1` under the folder `plant` in Objects. A variable appears when its param first has a value, and clients that subscribe hear each change as the router delivers it. On a relay, pick **OPC UA server** on the console's **Bridges** page; it listens on `127.0.0.1:4840` unless given an address, so give `0.0.0.0:4840` or one of the machine's addresses to serve the network.

Its namespace may be a gateway's. Serving `/plant/press` while a Modbus gateway reads a press there gives SCADA the press's points over OPC UA, with their quality.

### Variable Types

| Param | Variable |
|---|---|
| integer, float | Double, so a variable's type does not change when an integer param becomes a float |
| boolean | Boolean |
| text | String |
| a list of numbers, booleans or text | an array of Double, Boolean or String |
| a map, a mixed list, or a param whose values change kind | String, holding JSON |

A variable is typed by its first value and widened when a later value needs it: from numbers to text, never back. A param that is null is served as an empty value of any type until it has another.

### Status Codes

A gateway's quality beside its points becomes their status code:

- A point in the gateway's `_quality` is `Bad`, or `Uncertain` when the gateway lists it in `_status.doubtful` (read, but in doubt, such as a BACnet object out of service).
- Every point of a gateway whose `_status` is not `up` is `UncertainLastUsableValue`: the last value read, served as such.
- A value with no gateway beside it is `Good`.

A gateway's `_status` and `_quality`, and any param with a segment that starts with `_`, are not served as variables.

The source timestamp is when the value last changed. A change of status alone keeps it.

### Client Writes

Writes are off until `writes` is true; until then every variable is read only. With writes on, a client's write goes to the router as a SET of the param, and the variable holds it:

- A number written to a variable that holds an integer is an integer when it is whole, and a float otherwise.
- Text written to a variable that holds JSON must be JSON, and is set as the value it holds.
- A list written to a variable that is not a list, or the reverse, is refused with `BadTypeMismatch`, as is an empty value: a client does not clear a param.
- Writing part of an array (an index range) is refused with `BadIndexRangeInvalid`.
- A client writing faster than the router takes the writes is told `BadResourceUnavailable`.

`_status` counts writes and refusals and shows the last write and why it failed.

### Server Security

| Option | Default | Meaning |
|---|---|---|
| `security` | `none` | `none`: one endpoint, unsigned and anonymous. `encrypt`: signed and encrypted, with Basic256Sha256 and Aes256Sha256RsaPss |
| `username`, `password` | anonymous | The one user clients sign in as. Needs `security` `encrypt`, so the password never crosses the network in the open |
| `trust_clients` | false | Trust every client's certificate |
| `pki_dir` | `pki/opcua-server/<id>` | Where the server's certificate and its clients' are kept |

The server makes a certificate of its own in `pki_dir` the first time it starts, and keeps it; each server has a folder of its own, since the certificate names the server. With `encrypt`, a client's certificate is refused the first time it connects, and saved to `pki_dir/rejected/certs/`: move it to `pki_dir/trusted/certs/` to let that client in. With `trust_clients`, every client's certificate is trusted, which suits a bench, not a plant.

With `writes` on, no `username` and an address beyond this machine, any client that reaches the port may write every param under the namespace. The log says so when the server starts, and the console warns before it is saved.

### Server Options

| Option | Default | Meaning |
|---|---|---|
| `namespace` | `/plant` | The params served |
| `writes` | false | Let clients write the params |
| `endpoint_host` | the address it listens on, or this machine's name on `0.0.0.0` | The host name in the endpoints the server offers. Clients connect to the endpoint the server names, so give the name or address they reach it by |
| `namespace_uri` | `urn:clasp` | The OPC UA namespace of its nodes. OPC UA's own, `http://opcfoundation.org/UA/`, is refused |
| `security`, `username`, `password`, `trust_clients`, `pki_dir` | | See [Server Security](#server-security) |

`<namespace>/_opcua-server/<id>/_status`, where `<id>` is the bridge's id, says whether the server is listening, with `endpoint`, `points` (variables served), `writes`, `refused` and `last_write`. It is kept apart from `<namespace>/_status`, so a server can serve a gateway's namespace without taking the place of the gateway's status. A server that stops by itself ends the bridge, and the relay or the bridge service starts it again.

### When the Server Is Wrong

- **`cannot listen on ...`**: another program has the port. Pick another, or stop that program.
- **A client finds the server but cannot connect**: the endpoint it was given names a host the client cannot reach. Set `endpoint_host` to the name or address it reaches this machine by.
- **`BadSecurityChecksFailed` or `BadCertificateUntrusted` in the client**: the server has not trusted the client's certificate yet. Move it from `pki_dir/rejected/certs/` to `pki_dir/trusted/certs/`.
- **A client cannot sign in anonymously**: with a `username`, only that user may sign in.
- **A variable is `UncertainLastUsableValue`**: the gateway beside it is down. Its own `_status` says why.

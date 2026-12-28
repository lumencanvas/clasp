---
title: Console
description: The CLASP Console, a web UI for a running relay or router, and how to set up its first admin securely
order: 10
---

# Console

The CLASP Console is a web page served by the relay or router itself. It shows:

- an overview: messages in and out over the last hour, day or week, what needs attention, how clients connect and how much room is left;
- every connected client, with what it speaks, its scopes, its message rates and queue, what it subscribes to and whether it keeps up;
- the address space: every value held, by address, who listens to it and who may change it, with a form to set one;
- a live signal tap that names who wrote each value, a form to set a value or publish an event, and Check as, which asks whether a client may read or write an address;
- keys for clients, made and revoked in the console (see [Keys for Clients](#keys-for-clients));
- the application's own rules from its app config, in words, with a way to try a write as a user (see [App Rules](#app-rules));
- the rules the relay runs, which can be changed live (see [Automations](#automations));
- the protocol bridges the relay runs itself, such as OSC, Art-Net, DMX and MQTT, with what each opens on the machine and how it is doing (see [Bridges](#bridges));
- the server's listeners, the features built in and turned on, and every setting in effect, with secrets hidden, which an admin can change (see [Settings](#settings));
- the people allowed into the console, and an audit log of what they changed.

![The Overview: clients connected, messages in and out a second, values held, traffic over the last hour and what needs attention](../images/console/overview.webp)

A page that needs a feature the server has off says how to turn it on.

The console is off unless you turn it on. It needs nothing else: the page is built into the binary.

## Turn It On

```bash
clasp-relay --console
# or
clasp-router --console
```

It listens on `127.0.0.1:7380`, so only this machine can reach it. Its files go in `relay-console` in the working folder (`~/.clasp/console` for `clasp-router`); move them with `--console-data`. Back that folder up with the rest of the relay's data.

To reach a console on a server, tunnel to it:

```bash
ssh -L 7380:127.0.0.1:7380 you@your-server
# then open http://127.0.0.1:7380 on your own machine
```

Or put it behind a TLS proxy on the same machine that forwards a host name to `127.0.0.1:7380`, and tell the console that name, that it is behind TLS, and to take each person's address from the proxy:

```bash
clasp-relay --console --console-allowed-host console.example.com --console-secure-cookies --console-trust-proxy
```

The proxy must pass the original `Host` header on (the console compares it with each request's `Origin`, and refuses changes when they differ) and add the client's address to `X-Forwarded-For`. With nginx:

```nginx
location / {
    proxy_pass http://127.0.0.1:7380;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
}
```

Without `--console-trust-proxy`, every request seems to come from the proxy, so the sign-in limits below count everyone together. Do not pass it unless a proxy on this machine is the only way in: a client that could reach the console directly could then name its own address.

The console refuses to listen beyond loopback over plain HTTP unless you pass `--console-insecure`. Only do that on a network you trust: passwords would cross it in the clear.

## The First Admin

There is no default password. At first start the console prints a one-time setup link to the log:

```
CLASP Console needs its first admin. Open this link within 30 minutes: http://127.0.0.1:7380/setup#...
```

The same token is in `setup-token` in the console's data folder, readable only by the user the relay runs as. Until the link is used, anyone who can read the relay's log can become admin with it: where logs are collected elsewhere, use a password file instead (below). Open the link (through the tunnel, if the server is remote), choose the admin's name (`admin` unless you change it) and a password of at least 15 characters. The link then stops working. If it expires first, restart the relay for a new one.

For installs where no one is at a browser, such as an image or a configuration management run, give the password in a file instead:

```bash
clasp-relay --console --console-admin-password-file /run/secrets/console-admin
```

The file is read only while no admin exists.

## Clients, Values and the Tap

**Clients** lists everything connected, whatever it speaks, with its message rates, queue and drops. Pick one to see what it subscribes to, what its scopes let it touch and whether it keeps up; an operator can disconnect it there.

![Clients: each connected client with what it speaks, its subscriptions, message rates, queue and how long it has been connected](../images/console/clients.webp)

**Address space** holds every value the relay keeps, by address, as a client joining now would receive it. Pick a value to see who listens to it, who may change it and its recent history, or set a new one.

![The address space: every value the relay holds, grouped by the first part of its address, with a form to set one](../images/console/addresses.webp)

**Signal tap** shows signals as they cross the relay, with who wrote each, and saves what it caught as JSON Lines. The tap never slows real clients: when it cannot keep up it skips, and says how many.

![The signal tap: a live feed of values as they cross the relay, with the time, type, address, value and who wrote it](../images/console/tap.webp)

## People and Roles

Admins add people from **People and audit**. A new person gets a first password from the admin and must choose their own at first sign-in.

| Role | May |
|------|-----|
| viewer | See every page and use the signal tap |
| developer | Work inside the namespaces they are given, such as `/myapp`: see, tap, search the history of, set and publish to addresses there, make client keys that read or write there, and change rules whose addresses are all there |
| operator | Also set values, publish events, disconnect clients, make and revoke client keys, change rules, restart bridges, change the log level, export lists and the support bundle, and see recent changes |
| admin | Also add, change and remove people, read the audit log, make keys with an admin scope, change settings, and add, change and remove bridges |

The console always keeps at least one admin who can sign in.

A developer is given one or more namespaces when added, or when their role is changed to developer: address prefixes such as `/myapp` or `/shared/lights`, each including everything under it. The relay holds them to those addresses, not only the pages: the value list, the tap and History show only what is inside (asking for everything reads each namespace), setting, publishing, **Check as a client** and who listens outside them are refused, a client key they make may only read or write patterns inside them, they see and revoke only the keys they made, and they see and change only rules whose trigger, conditions and actions are all inside. The rest of the console, such as Overview, Clients and Ways in, they see as a viewer does; they do not disconnect clients, export lists, restart bridges or change the log level. Changing someone's namespaces ends their sign-ins, and a person whose role changes from developer loses them. A key for scripts cannot act as a developer.

The audit log below the people lists what was done through the console, newest first, with who did it, from which address, and whether the chain of hashes is intact. Filter it by person, by what they did, by the last hour, day, week or 30 days, and by text in what it was done to, the detail or the address. **Save as JSON Lines** saves every entry the filters show, oldest first, as they are in `audit.log`, hashes included; saving it is recorded too.

![People and audit: an admin and two developers, one working in /lights and one in /sensors and /door, beside the form to add a person](../images/console/people.webp)

## Keys for Clients

With sign-in on (`--auth-port`), **Access** makes keys for clients: a label, one or more scopes such as `write:/lights/**`, and an expiry. The key is shown once; the console keeps only its hash, in `keys.json` in its data folder. The relay accepts these keys beside its other tokens, so a client connects with one at once. Revoking a key also disconnects every client holding it. A key no longer in use can then be forgotten.

## Keys for Scripts

A script calls the console's own API, the one its pages use, with a key made under **Keys for scripts** on **People and audit**. An admin names the key, picks the role it acts with (viewer, operator or admin) and how long it works (30 days, 90 days, a year, or until revoked). The key, starting `clasp_ck_`, is shown once; the console keeps its SHA-256 hash in `api-keys.json` in its data folder, with when and from where it was last used. A key goes when the admin who made it is removed or stops being an admin, and stays theirs when they are renamed.

```bash
curl -H "Authorization: Bearer $CLASP_CONSOLE_KEY" http://127.0.0.1:7380/api/overview

curl -H "Authorization: Bearer $CLASP_CONSOLE_KEY" \
  -H "content-type: application/json" \
  -d '{"address": "/show/scene", "value": 2}' \
  http://127.0.0.1:7380/api/params
```

A script needs neither a cookie nor the console's own request header. A key acts as a person with its role would, and each change it makes is in the audit log as its label and id. A key never adds or changes people or makes, lists or revokes keys. Revoking a key stops it at once; removing the person who made a key revokes it too. The signal tap's **Same thing from code** shows each value set or event sent from the page as the call a script makes.

## App Rules

With an app config (`--app-config app.json`, see [App Config](../server/app-config.md)), **App rules** shows it in words: the scopes each user's token gets, the write rules in the order they are tried with their checks, which values each client sees and which fields are taken out before it receives them, and the sign-in limits. Warnings about the file, such as a `**` before the last segment of a path, are shown at the top.

**Try a write** asks whether a user may set a value at an address, against the values held now, without writing anything: whether a scope of their token allows it, which write rule decides, and how each of its checks decided, naming the state it read. The page also shows what the writer would be told: when a check refuses on state the writer may not see, only that the rules refused it. Anyone who may use the tap may try a write; a developer only inside their namespaces.

![App rules: a write tried as bob, refused by rule 3 because the room's creatorId is not bob, beside the scopes his token would get](../images/console/app-rules.webp)

An admin replaces the app config with **Replace**: edit it or load a file, **Check** it with the relay's own reader, then save it. A file the relay could not use is not saved. The relay reads the file when it starts, so a saved file is used from the next restart; until then the page says the file differs from what is in force. Saving is in the audit log. **Download** saves what is in force, every default filled in.

## Automations

With a rules file (`--rules rules.json`; a file holding `{"rules": []}` is enough), **Automations** lists each rule in plain words with how often it fired and when it last did. Operators turn rules on and off, add, edit and remove them, with a form or as JSON; a developer does the same for rules wholly inside their namespaces. A change is live at once and written back to the rules file in the [documented format](../reference/rules-schema.md), so it outlasts a restart. Interval rules follow the change within a second.

![Automations: four rules written as sentences, each with whether it is on, how often it fired, and a note where one rule watches another](../images/console/automations.webp)

A patch is the simple rule: one control drives another address, as it is, from one range to another, as on or off, or upside down. **Learn** fills in an address by watching for the first one that moves twice, ignoring the ones already moving.

The page also lists the lenses loaded with `--lenses`, in the order they apply, with the names of their settings but not their values.

## Ways In

**Ways in** lists every door into the relay: the WebSocket, QUIC, MQTT and OSC listeners, the token API, rendezvous, health, metrics and the console itself. For each it shows where it listens, who can reach it (this machine only, the local network, or every network the machine is on), what it asks for (a token, a key, or nothing, as OSC has no sign-in), and how many clients use it now. A door open to every network that asks for nothing is called out at the top.

**Where does it land** answers the question a person wiring up a device asks first. Pick how a message comes in (a CLASP client, the MQTT door, the OSC door, or one of the relay's bridges), type the address the device uses (an MQTT topic, an OSC path, a DMX universe and channel), and the page shows the CLASP address it becomes, with the namespace flags and bridge namespaces applied. Under it are the value held there, who listens and who may change it, with links to watch it in the signal tap.

## History

On a relay that keeps a journal (`--journal <file>` or `--journal-memory`), **History** shows what the relay remembers of past writes: where the record is kept, how many entries it holds, and from when.

- **Search** finds writes and events under an address pattern, by who wrote them, of some kinds, in the last 15 minutes, hour or day, or in all that is kept. Results come newest first and save as JSON Lines.
- **Go back in time** shows each address under a pattern as it was at a moment, next to its value now. Operators pick the ones that differ and put them back; each is set again as a person would set it by hand, so subscribers hear it and the audit log records it under their name.

One search reads at most 200,000 entries. When it stops there, the page says how far back it read; narrow the time or the pattern to go further. An address last written before the record began, or before what was read, has no past value to show. Seeing history shows every value written, so it needs the same role as the signal tap.

## Cluster

**Cluster** shows this pod. On a cluster (`--nats-url`) it adds whether the pod is connected to NATS, how often it reconnected, what it lost by falling behind or while NATS was away, the other pods it hears (each pod beats every 3 seconds and one silent for 10 is taken as gone), the cluster settings in force, and what the test cluster measured when a NATS server was killed or a pod was cut off. On a relay on its own it shows the clients now and the busiest minute, and when a cluster is worth it.

**What size of server** takes the clients expected and the messages each receives a second, and names the smallest server that holds them, from [Capacity and Sizing](capacity.md). Each figure says whether it was measured or estimated.

## Federation

On a relay built with federation, **Federation** shows both ends of a link. A leaf (`--federation-hub`) shows its link to the hub: connected, connecting, trying again (why, and when the next try is) or stopped, the namespaces each side declared, and what it has received. A hub lists the sites linked to it now, with their namespaces and where they connect from.

**Link a site** makes a key that lets one site receive only its namespaces (`federation:` and `read:` scopes, revoked on **Access** to unlink the site) and gives the command the site's relay starts with. On a relay that checks no tokens it gives the command alone, and says that any relay that reaches it can link. See [Federation](../server/federation.md).

## Bridges

On a relay built with bridges, **Bridges** lists the protocol bridges the relay runs (see [Run by the Relay](../protocols/README.md#run-by-the-relay)). For each it shows:

- whether it runs, is starting, is trying again (with why and when), or waits for its settings to be fixed;
- what it opens on the machine: the port it listens on and whether on every network interface, the broker or server it connects to, the serial or MIDI port it holds, and where it sends;
- messages in and out with when each last moved, what it dropped, and the last problem;
- its namespace, with links to watch it in the signal tap and to its values.

An admin adds a bridge by picking a protocol and filling in its address, output and options. Serial and MIDI ports on the machine are listed to pick from, USB serial ports first with what each device says it is, and listening addresses are offered for every interface, this machine only, or one interface. As the form changes, the relay checks the bridge with the checks a save makes, says what it would open, and says whether the port it would listen on is taken now, naming the bridge that holds it if one does. A bridge is live once saved, and kept in the bridges file. Admins also turn bridges off and on, change and remove them; turning one off or removing it gives its port or device back at once. Operators restart a bridge.

A bridge's password or token is never sent to the page: it shows as kept, and saving the bridge keeps it unless a new one is typed.

A Modbus, OPC UA, S7, MELSEC, FINS, Logix, ADS, BACnet, KNX, IEC 104, CAN, J1939, CANopen or M-Bus gateway's points are a table, one row a point, with its source, type, byte order (Modbus only), access, unit, gain, range, deadband and poll group, and more on a second row. For OPC UA the source is a node id and the type may be left to the server, and **Browse the server** looks through it with the settings in the form, to pick variables as points with their unit and range; for Logix the source is a tag's name, and **Browse the controller** lists its tags, programs, structures and arrays the same way; for ADS the source is a TwinCAT symbol's name (`MAIN.fTemp`), and **Browse the PLC** lists its programs, global lists, structures and arrays; for BACnet the source is an object (`AV3`, `BO1.priority-array[8]`), and **Browse the device** lists its objects with their names, values and units; for M-Bus the source is a meter and its record (`5 energy`), and **Browse the bus** searches for meters, a step at a time, and lists each meter's records with their values; for CANopen the source is a node and an object (`5 6041`, or `5 Statusword` with the node's EDS file), and **Browse the network** lists the nodes that answer, then a node's state, identity and objects with their values; the bridge's card says where it keeps certificates when it uses them. **Paste CSV** reads a tag list from a spreadsheet or PLC software (or loads the file), **Download CSV** writes the points out, and a point the check refuses is marked in the table. Writes to the device stay off until **writes** is turned on, and the form says what that lets through. A Sparkplug B gateway has no points: give it the broker, and every metric its edge nodes announce comes through. A Sparkplug B edge node is the other way round: the params under its namespace go out as one node's metrics. So is an OPC UA server: the params under its namespace are served as variables, for SCADA to read and, with writes on, to write; the form warns when anyone on the network could write. Zigbee2MQTT, Z-Wave JS UI, ChirpStack and The Things Stack have no points either: give the broker (for The Things Stack, the cluster, the application's username and an API key), and their devices come through as they are listed or heard. An OPC UA PubSub gateway has none: give the multicast group, this machine's address or a broker, and every data set heard comes through; **Listen for publishers** shows what is heard for a few seconds, publishers, then data sets, then fields with their values, before anything is saved. See [OPC UA PubSub](../protocols/opcua-pubsub.md), [Industrial Gateways](../protocols/industrial.md), [Sparkplug B](../protocols/sparkplug.md), [OPC UA](../protocols/opcua.md#serving-the-router), [Zigbee2MQTT](../protocols/zigbee2mqtt.md), [Z-Wave JS UI](../protocols/zwave-js-ui.md) and [LoRaWAN](../protocols/lorawan.md).

## Diagnostics

**Diagnostics** answers what an operator on call asks first.

![Diagnostics: health checks grouped by security, certificate and ways in, each saying what it found and what to do](../images/console/diagnostics.webp)

- **Is it healthy** runs checks when the page opens and on **Run all**: does each TCP listener take a connection, do clients need a token, are MQTT or OSC open without one, is the console reachable over plain HTTP from the network, when does the `--cert` certificate end (it warns from 21 days), can the relay write the folders of its snapshot, journal, rules, registry, bridges and console data and is there room on those disks, is the log keeping up, is there room for more clients, does every client keep up, were clients refused at sign-in in the last hour, and, where they are on, the cluster bus and the federation link. Each says what it found and, when something needs doing, what to do, with a link to the setting.
- **Who is falling behind** lists the clients with messages waiting or dropped, what they lost by signal type, and lets operators disconnect one. When a client's queue is full a value waiting for an address is replaced by the newer one, an event is refused (1,000 in 10 seconds disconnects the client so it starts again from the current values), and a stream, gesture or timeline frame pushes out the oldest one waiting.
- **What clients are told no** counts every ERROR the relay answered a CLASP client with, by code, in the last hour, day or week and since the relay started, with what the newest of each said; the connected clients refused most and what they were last told; and the newest 50 refused sign-ins with the name the client gave and where it came from, since such a client never shows on **Clients**. MQTT and OSC clients are answered in their own protocols and are not counted.
- **Log level** changes what the relay logs until it restarts, spelled as `RUST_LOG` is, with presets and a way back to the level it started with. Operators may change it; each change is in the audit log.
- **Warnings and errors lately** shows the newest 200 the relay logged, with tokens and passwords taken out.
- **Raw metrics** shows the Prometheus counters when the relay records them (`--metrics-port`).

**Support bundle** downloads one JSON file to send to someone helping: the version, every setting with secrets hidden, the checks, the clients behind or refused (with their names and addresses), the warnings, the last hour's samples and the metrics. Look through it before sending it on. Making one is in the audit log.

## Settings

**Settings** shows every flag of the relay: its value now (never a secret's), where that value comes from (set here, the command line, the environment or the default), and what it does. An admin changes any of them in three steps:

1. Change one or more settings. Nothing happens yet: the changes wait in a tray at the foot of the page.
2. **Check the change.** The relay reads it with its own command line parser and startup checks, makes sure the files it names are there (or, for files it creates, their folder), and tries each address it would newly listen at. The tray also gives the command line, docker compose service and systemd unit that start the relay this way elsewhere, with secrets as placeholders.
3. **Apply and restart.** The relay finishes what it was doing as it does on SIGTERM (clients are told to reconnect, state is written), then starts again on the change. You stay signed in.

![Settings: the relay's ways in with what each asks of clients, and the features built in and turned on](../images/console/settings.webp)

If the relay does not start on the change, or stops within five seconds of starting, it goes back to the settings before by itself, and the page says why. A change to the console's own flags (`--console-*`), which could lock you out, goes back unless an admin keeps it within two minutes of the relay starting on it; any other change can be held to the same rule. **Restart the relay** restarts it without a change.

A change waiting for a restart, one that must be kept before it goes back, and a relay in safe mode also show as a chip in the top bar on every page, which opens Settings.

**Changes now, without a restart** lists what the relay changes while it runs: for now the log level, changed on **Diagnostics** and back to the start value when the relay restarts.

Settings set here are kept in `settings.json` in the console's data folder, readable by its owner only since it may hold secrets, and put over the command line at each start: a flag set here replaces the command line's value, and **Back to the command line** hands it back. A value read from an environment variable can be replaced here but not turned off. The console does not change `--console`, `--console-data`, `--console-reset-password` or `--console-safe-mode`.

If settings set here keep the relay from starting, start it with `--console-safe-mode`: it starts on the command line alone, each setting shows the value saved here beside the one in force, and changes made in the console are saved for the next start without the flag.

Restarting in place needs a Unix system. Elsewhere a change is saved and applies the next time the relay is started. A relay embedded as a library shows its settings and does not change them.

## Forgotten Password

An admin can set a new password for anyone else. For your own, or the last admin's, run on the server:

```bash
clasp-relay --console-data /path/to/relay-console --console-reset-password admin
```

Stop the relay first: while it runs, the command refuses, since the running console would write its own copy of the people over the change. It reads the new password from one line on standard input (pipe it in, as it is not hidden as you type), unlocks the account and exits. Anyone who can run it already controls the console's data folder.

## Security

- Passwords are stored as Argon2id hashes, and the console checks at most two at a time: past 16 waiting, a sign-in is answered "busy" before any work is done, so a flood of sign-ins cannot take the relay's memory.
- Each sign-in attempt counts against its address before the password is checked, and a successful one is given back. After ten failures within 15 minutes the address waits out the rest of them. IPv6 addresses count by their /64. 100 failures in a row lock the account until an admin or `--console-reset-password` unlocks it; attempts at a locked account count too.
- A sign-in lasts until 30 minutes without activity or 12 hours, whichever comes first, and ends at once when the person's password or role changes.
- The sign-in cookie is HttpOnly and SameSite=Strict. Every change must come from the console's own page, and requests for any host name the console does not answer to are refused.
- Every change made through the console (values set, clients disconnected, people changed, sign-ins) is written to `audit.log` in its data folder. Each entry holds the hash of the one before it, and **People and audit** says whether the chain is intact.
- A value set from the console reaches subscribers like any client's write, with the writer `console:<name>`. A disconnected client receives error 503 with the reason given, and may reconnect unless its token is revoked.
- The signal tap sees everything on the server, regardless of client scopes. Give the console only to people who may see all traffic. Eight taps can be open at once, two per person; a page that stops reading is cut off after 10 seconds, and an open tap does not keep an idle sign-in alive.
- Client keys are stored as SHA-256 hashes; the key itself is shown once, when it is made. Making, revoking and forgetting a key are audited.
- Keys for scripts (`clasp_ck_`) are stored as SHA-256 hashes and shown once. Only an admin signed in as a person makes or revokes them; a request carrying one skips the console's same-origin checks, since a browser never adds the header itself.
- A rule change rewrites the rules file in one step, keeping its permissions. Rules are checked as the rules file is: an action names one address, never a pattern.
- Only admins change settings or restart the relay. Each change is audited by flag and value, and a secret's value never reaches the audit log or the page: it is shown as set or not.
- Only admins add, change and remove bridges, since a bridge opens ports and devices on the machine. Each change is audited with the bridge's settings, secrets left out; the bridges file is readable by its owner only. A WebSocket or HTTP bridge lets its own clients write to the router as the bridge, under its namespace: it listens on this machine only unless its address says otherwise, and the page says when it takes them from the whole network.
- An admin can have the relay read and write files wherever the user it runs as may: a setting naming a file or folder (the journal, TLS certificates, the rules file), a bridge's certificates folder, or the folder an IEC 61850 bridge saves files in. Run the relay as a user of its own that can reach only what it needs, and give the admin role only to people you would give that user to.
- The data folder is locked while the console runs, so two consoles cannot share one.

## Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--console` | off | Serve the console |
| `--console-bind` | `127.0.0.1:7380` | Where it listens |
| `--console-data` | `relay-console` | Its people, audit log and setup token |
| `--console-admin-password-file` | none | Make the first admin from this file instead of a setup link |
| `--console-admin-name` | `admin` | Name of the first admin |
| `--console-insecure` | off | Allow a bind beyond loopback over plain HTTP |
| `--console-allowed-host` | none | Another host name to answer to, such as a proxy's (repeatable) |
| `--console-secure-cookies` | off | Mark the cookie Secure, behind a TLS proxy |
| `--console-trust-proxy` | off | Behind a proxy on this machine: take the client's address from the last `X-Forwarded-For` entry of requests from loopback |
| `--console-reset-password` | none | Set a password from standard input, then exit |
| `--console-safe-mode` | off | Start on the command line alone, leaving out settings set in the console |

## Embedding

An application that embeds `clasp-router` can serve the same console with the `clasp-console` crate:

```rust
let config = clasp_console::ConsoleConfig::new("/var/lib/myapp/console");
let console = clasp_console::Console::new(config, router.admin(), Default::default())?;
tokio::spawn(console.serve());
```

`Router::admin()` returns the operator handle the console uses. Other tools can use it directly: it lists sessions and their subscriptions, pages through the address space, sets values, disconnects sessions and opens taps.

`Console::use_keys` makes client keys work (put the same `Keys` in the router's token validator chain), `Console::use_rules_file` names the file rule changes are written to, and `Console::use_lenses` lists the lenses. The Automations page needs the crate's `rules` feature.

---
title: Console
description: The CLASP Console, a web UI for a running relay or router, and how to set up its first admin securely
order: 10
---

# Console

The CLASP Console is a web page served by the relay or router itself. It shows:

- every connected client, with what it speaks, its scopes, what it subscribes to and whether it keeps up;
- the address space: every value held, by address, with a form to set one;
- a live signal tap;
- the server's listeners, the features built in and turned on, and every setting in effect, with secrets hidden;
- the people allowed into the console, and an audit log of what they changed.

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

## People and Roles

Admins add people from **People and audit**. A new person gets a first password from the admin and must choose their own at first sign-in.

| Role | May |
|------|-----|
| viewer | See every page and use the signal tap |
| operator | Also set values and disconnect clients |
| admin | Also add, change and remove people, and read the audit log |

The console always keeps at least one admin who can sign in.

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

## Embedding

An application that embeds `clasp-router` can serve the same console with the `clasp-console` crate:

```rust
let config = clasp_console::ConsoleConfig::new("/var/lib/myapp/console");
let console = clasp_console::Console::new(config, router.admin(), Default::default())?;
tokio::spawn(console.serve());
```

`Router::admin()` returns the operator handle the console uses. Other tools can use it directly: it lists sessions and their subscriptions, pages through the address space, sets values, disconnects sessions and opens taps.

---
title: Two Browser Tabs
description: Share cursors between two browser tabs with one Docker command and one HTML file
order: 2
---

# Two Browser Tabs

The shortest way to see CLASP work: a relay, one HTML file, and the same page open twice. Each tab shows the other one's mouse cursor. You need Docker and a browser. There is no build step.

## 1. Start a relay

```bash
docker run --rm -p 7330:7330 ghcr.io/lumencanvas/clasp-relay
```

It has no password, so anyone who can reach port 7330 can read and write everything. That is fine on your own machine.

## 2. Save this as `cursors.html`

```html
<!doctype html>
<meta charset="utf-8">
<title>Shared cursors</title>
<style>.cursor { position: fixed; width: 16px; height: 16px; border-radius: 50%; background: teal; }</style>
<p>Open this page in two tabs or windows and move the mouse.</p>
<script src="https://unpkg.com/@clasp-to/core"></script>
<script type="module">
  const client = new CLASP.Clasp('ws://localhost:7330');
  await client.connect();

  const me = '/cursors/' + Math.random().toString(36).slice(2);
  const dots = {};

  client.on('/cursors/*', (pos, address) => {
    if (address === me) return;
    if (!pos) { dots[address]?.remove(); delete dots[address]; return; }
    const dot = dots[address] ??= document.body.appendChild(document.createElement('div'));
    dot.className = 'cursor';
    dot.style.left = pos.x + 'px';
    dot.style.top = pos.y + 'px';
  });

  addEventListener('pointermove', (e) => client.set(me, { x: e.clientX, y: e.clientY }));
  addEventListener('pagehide', () => client.set(me, null));
</script>
```

## 3. Open it twice

Double-click the file, then open it again in a second window. Put the windows side by side and move the mouse in one: a dot moves in the other. Close one, and its dot goes away.

## What happened

- The script tag gives you one global, `CLASP`. `CLASP.Clasp` is the client.
- `client.set(address, value)` stores a value at an address on the relay and sends it to everyone subscribed. Stored values are called params.
- `client.on('/cursors/*', ...)` subscribes to every address one level under `/cursors`. A tab that opens later gets the current values at once, so it sees cursors that are not moving.
- A client gets its own params back too, which is why the callback skips its own address.

To use a client you built from this repository instead of the published one, run `npm run build` in `bindings/js/packages/clasp-core` and point the script tag at its `dist/index.global.js`.

## Noticing that a player left

The `pagehide` line covers a tab that closes normally. It does not run when the browser crashes, the laptop sleeps or the network drops, and the relay does not tell other clients that someone left. The last value stays. So send a heartbeat, and let each tab decide who is gone.

Replace the `pointermove` line with this:

```javascript
let pos = { x: 0, y: 0 };
const send = () => client.set(me, pos, { ttl: 10 });
addEventListener('pointermove', (e) => { pos = { x: e.clientX, y: e.clientY }; send(); });
setInterval(send, 2000);
```

Add this as the second line of the `client.on` callback, after the check for `me`:

```javascript
    seen[address] = Date.now();
```

And this after `const dots = {};`:

```javascript
const seen = {};
setInterval(() => {
  for (const address in dots) {
    if (Date.now() - seen[address] > 6000) { dots[address].remove(); delete dots[address]; }
  }
}, 1000);
```

A player who comes back appears again with the next heartbeat.

`ttl: 10` is the third part. It asks the relay to forget the param when nothing has read or written it for 10 seconds:

| TTL expiry does | TTL expiry does not |
|---|---|
| Remove the stored value, so the relay does not collect old cursors | Tell subscribers. No callback runs when a param expires |
| Keep dead cursors from tabs that open much later | Happen on the second. The relay looks for expired params once a minute |

That is why the tabs keep their own `seen` times. Without a `ttl`, a param lasts an hour after its last use on a relay with default settings.

Browsers slow down timers in tabs you cannot see, down to once a minute. A hidden tab can then look gone to the others until you return to it.

## Which package

| Package | Use it when |
|---|---|
| `@clasp-to/core` | By default. The client: params, events, streams, subscriptions. This page uses it |
| `@clasp-to/sdk` | You also want encrypted rooms, accounts on a relay with auth, or code that writes relay, bridge and rule configs. It contains core |

With npm it is `npm install @clasp-to/core` and `import { Clasp } from '@clasp-to/core'`; the rest of the code is the same.

## Next steps

- [First Connection](first-connection.md): the same between a Node.js program and a Python one
- [Signal Types](../core/signals.md): when to use params, events and streams
- [JavaScript SDK](../sdk/javascript.md): the whole client
- [Limits](../concepts/limits.md): what CLASP does not do
- [Relay Server](../deployment/relay.md): run a relay other people can reach, with TLS and tokens

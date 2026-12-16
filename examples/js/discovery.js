/**
 * CLASP Discovery Example
 *
 * Demonstrates finding CLASP routers from JavaScript:
 * - Rendezvous discovery: ask a rendezvous server which routers are registered
 * - Filtering by tag
 * - Local discovery: probe this machine for routers
 * - Manual connection with a known URL
 * - Watching for routers that appear and disappear
 *
 * Discovery lives in @clasp-to/sdk (discover, discoverLocal, watch), not in
 * @clasp-to/core. mDNS and UDP broadcast discovery exist in the Rust
 * crate clasp-discovery, but the JavaScript packages do not have them, and a
 * browser cannot do either. From JavaScript you ask a rendezvous server over
 * HTTP, which works everywhere.
 *
 * Routers do not announce themselves to a rendezvous server. Something has
 * to register them, using the server's HTTP API. This example does that for
 * you with a few lines of fetch (see register below), so there is something
 * to find, and removes its entries when it finishes.
 *
 * Usage:
 *   # A router, and a rendezvous server beside it (the relay has one built in)
 *   clasp-relay --ws-port 7330 --rendezvous-port 7340
 *
 *   node discovery.js
 *
 * Environment:
 *   CLASP_URL         the router to register and connect to (ws://localhost:7330)
 *   RENDEZVOUS_URL    the rendezvous server (http://localhost:7340)
 *   RENDEZVOUS_TOKEN  only if the rendezvous server asks for a token
 */

import { Clasp } from '@clasp-to/core';
import { discover, discoverLocal, watch } from '@clasp-to/sdk';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';
const RENDEZVOUS_URL = (process.env.RENDEZVOUS_URL || 'http://localhost:7340').replace(/\/+$/, '');
const RENDEZVOUS_TOKEN = process.env.RENDEZVOUS_TOKEN;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Register a router with the rendezvous server. The answer holds the entry's
// id and a secret that only the registrant has, needed to remove it again.
async function register(device) {
  const headers = { 'Content-Type': 'application/json' };
  if (RENDEZVOUS_TOKEN) headers.Authorization = `Bearer ${RENDEZVOUS_TOKEN}`;
  const res = await fetch(`${RENDEZVOUS_URL}/api/v1/register`, {
    method: 'POST',
    headers,
    body: JSON.stringify({ features: ['param', 'event', 'stream'], ...device })
  });
  if (!res.ok) throw new Error(`Registering ${device.name} failed: HTTP ${res.status}`);
  return res.json();
}

async function unregister(entry) {
  await fetch(`${RENDEZVOUS_URL}/api/v1/unregister/${entry.id}`, {
    method: 'DELETE',
    headers: { Authorization: `Bearer ${entry.secret}` }
  });
}

// Try the discovered routers in turn and keep the first that answers.
// Entries can be stale (a router that went away before its entry expired),
// so a real client has to expect some of them to fail.
async function connectToFirstAvailable(servers) {
  for (const server of servers) {
    const client = new Clasp(server.url, {
      name: 'Discovery Client',
      reconnect: false,
      connectionTimeout: 2000
    });
    try {
      await client.connect();
      return { client, server };
    } catch (err) {
      console.log(`  ${server.name} (${server.url}) did not answer: ${err.message}`);
      client.close();
    }
  }
  return null;
}

async function main() {
  console.log('=== CLASP Discovery Example ===\n');

  // Is there a rendezvous server to talk to?
  try {
    const health = await fetch(`${RENDEZVOUS_URL}/api/v1/health`);
    if (!health.ok) throw new Error(`HTTP ${health.status}`);
  } catch (err) {
    console.log(`No rendezvous server at ${RENDEZVOUS_URL} (${err.message}).`);
    console.log('Start one with: clasp-relay --ws-port 7330 --rendezvous-port 7340');
    return;
  }
  console.log(`Rendezvous server: ${RENDEZVOUS_URL}`);

  // Put two routers on the server so there is something to find.
  const entries = [];
  entries.push(await register({
    name: 'Studio Router',
    endpoints: { ws: CLASP_URL },
    tags: ['studio']
  }));
  // Nothing listens at this URL, like a router that went away but whose
  // entry has not expired yet.
  entries.push(await register({
    name: 'Stage Router',
    endpoints: { ws: 'ws://127.0.0.1:1' },
    tags: ['stage']
  }));
  console.log('Registered "Studio Router" and "Stage Router"');

  try {
    // =====================
    // 1. Rendezvous Discovery
    // =====================
    console.log('\n--- 1. Rendezvous Discovery ---');
    console.log('Asking the rendezvous server for registered routers...\n');

    const servers = await discover({
      rendezvousUrl: RENDEZVOUS_URL,
      token: RENDEZVOUS_TOKEN,
      timeout: 3000
    });

    servers.forEach((server) => {
      console.log(`[FOUND] ${server.name}`);
      console.log(`        URL: ${server.url}`);
      console.log();
    });
    console.log(`Discovered ${servers.length} server(s)`);

    // =====================
    // 2. Connect to First Available
    // =====================
    if (servers.length > 0) {
      console.log('\n--- 2. Connecting to First Available ---');

      const found = await connectToFirstAvailable(servers);
      if (found) {
        const { client, server } = found;
        console.log(`Connected to: ${server.name} at ${server.url}`);
        console.log(`Session: ${client.session}`);

        // Do something with the connection
        client.on('/discovery/**', (value, address) => {
          console.log(`[${server.name}] ${address} = ${JSON.stringify(value)}`);
        });
        await sleep(100);
        client.set('/discovery/hello', `hello from ${server.name}`);

        await sleep(500);
        client.close();
      } else {
        console.log('No discovered router answered.');
      }
    }

    // =====================
    // 3. Discovery with Filtering
    // =====================
    console.log('\n--- 3. Filtered Discovery ---');
    console.log('Searching for routers tagged "studio"...\n');

    const filteredServers = await discover({
      rendezvousUrl: RENDEZVOUS_URL,
      token: RENDEZVOUS_TOKEN,
      tag: 'studio',
      timeout: 3000
    });

    console.log(`Found ${filteredServers.length} server(s) with the tag`);
    filteredServers.forEach((s) => {
      console.log(`  - ${s.name}: ${s.url}`);
    });

    // =====================
    // 4. Local Discovery
    // =====================
    console.log('\n--- 4. Local Discovery ---');
    console.log('Probing this machine for routers (no rendezvous server needed)...\n');

    // Checks localhost ports 7330-7339, and counts a router there if its
    // HTTP auth endpoint (20 ports higher, 7350-7359) answers. A router on
    // other ports, or without an auth port, is not found this way.
    const local = await discoverLocal({ timeout: 1000 });
    console.log(`Local probe found ${local.length} server(s)`);
    local.forEach((s) => {
      console.log(`  - ${s.name}: ${s.url}`);
    });

    // =====================
    // 5. Manual Connection
    // =====================
    console.log('\n--- 5. Manual Connection ---');
    console.log('When you already know the URL, skip discovery. Share it as text or a QR code.\n');

    // Example: Connect with known URL
    console.log(`Manual URL: ${CLASP_URL}`);

    const manual = new Clasp(CLASP_URL, { name: 'Manual Client', reconnect: false, connectionTimeout: 2000 });
    try {
      await manual.connect();
      console.log('Manual connection successful!');
      console.log(`Session: ${manual.session}`);
    } catch (err) {
      console.log(`Could not connect to ${CLASP_URL}: ${err.message}`);
    }
    manual.close();

    // =====================
    // 6. Continuous Discovery
    // =====================
    console.log('\n--- 6. Continuous Discovery ---');
    console.log('Watching for routers joining/leaving (about 7 seconds)...\n');

    // watch() polls the rendezvous server (every second here) and reports
    // changes. The first poll reports every router already registered.
    const stop = watch((event) => {
      if (event.type === 'found') {
        console.log(`[+] Router joined: ${event.name} at ${event.url}`);
      } else if (event.type === 'lost') {
        console.log(`[-] Router left: ${event.name}`);
      } else if (event.type === 'error') {
        console.log(`[!] Discovery error: ${event.error.message}`);
      }
    }, { rendezvousUrl: RENDEZVOUS_URL, token: RENDEZVOUS_TOKEN, interval: 1000 });

    await sleep(2000);
    console.log('(registering "Late Router")');
    const late = await register({
      name: 'Late Router',
      endpoints: { ws: 'ws://127.0.0.1:2' },
      tags: ['studio']
    });

    await sleep(2500);
    console.log('(removing "Late Router")');
    await unregister(late);

    await sleep(2500);
    stop();
  } finally {
    // Remove what this example registered
    await Promise.all(entries.map(unregister));
  }

  console.log('\n=== Discovery demo complete ===');
}

main().catch(console.error);

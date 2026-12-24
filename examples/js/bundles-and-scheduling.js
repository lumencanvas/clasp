/**
 * CLASP Bundles & Scheduling Example
 *
 * Demonstrates atomic bundles and scheduled execution:
 * - Atomic bundles: Multiple messages executed together
 * - Scheduled bundles: Execute at a specific future time
 * - Mixed bundles of params and events
 *
 * A bundle holds `set` entries (params) and `emit` entries (events):
 *
 *   client.bundle([
 *     { set: ['/light/1', 1.0] },
 *     { emit: ['/cue/done', { cue: 'crossfade' }] }
 *   ], { at: client.time() + 2_000_000 });   // optional: server time in microseconds
 *
 * The router does not send a client its own events, so this example uses
 * two clients: a controller that sends the bundles and a watcher that prints
 * what arrives.
 *
 * Usage:
 *   node bundles-and-scheduling.js
 */

import { Clasp } from '@clasp-to/core';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  console.log('=== CLASP Bundles & Scheduling Example ===\n');

  const client = new Clasp(CLASP_URL, { name: 'Bundle Demo' });
  await client.connect();
  console.log('Connected to CLASP server');

  const watcher = new Clasp(CLASP_URL, { name: 'Bundle Watcher' });
  await watcher.connect();
  console.log('Watcher connected (prints everything the bundles deliver)');

  // Subscribe to see all changes
  watcher.on('/show/**', (value, address, meta) => {
    // A value that arrives with `meta` is the router's snapshot of state it
    // already held when we subscribed. Skip it: we only want to see changes.
    if (meta) return;
    const time = new Date().toISOString().slice(11, 23);
    console.log(`[${time}] ${address} = ${JSON.stringify(value)}`);
  });

  // Wait for subscription to be active
  await sleep(100);

  // =====================
  // 1. Atomic Bundle
  // =====================
  console.log('\n--- 1. Atomic Bundle ---');
  console.log('Setting multiple values atomically...');

  // The router checks every entry against the token's scopes and the write
  // rules before it applies any: if one is not allowed, none of them happen.
  // (A SET that a lock refuses fails on its own; the rest still apply.)
  client.bundle([
    { set: ['/show/scene/active', 'sunset'] },
    { set: ['/show/lights/1/brightness', 0.8] },
    { set: ['/show/lights/1/color', { r: 255, g: 180, b: 100 }] },
    { set: ['/show/lights/2/brightness', 0.6] },
    { set: ['/show/lights/2/color', { r: 255, g: 150, b: 80 }] },
    { emit: ['/show/scene/activated', { name: 'sunset', time: Date.now() }] }
  ]);
  console.log('Atomic bundle sent!');

  await sleep(500);

  // =====================
  // 2. Scheduled Bundle
  // =====================
  console.log('\n--- 2. Scheduled Bundle ---');

  // Get current server time (microseconds, synchronized with the router)
  const serverTime = client.time();
  console.log(`Server time: ${serverTime}`);

  // Schedule a bundle to execute 2 seconds from now
  const executeAt = serverTime + 2_000_000; // 2 seconds in microseconds
  console.log(`Scheduling bundle for: ${new Date(executeAt / 1000).toISOString()}`);

  client.bundle([
    { set: ['/show/scheduled/counter', 1] },
    { emit: ['/show/scheduled/triggered', { scheduled: true }] }
  ], { at: executeAt });

  console.log('Scheduled bundle sent! Waiting for execution...');

  // Wait for the scheduled time
  await sleep(2500);

  // =====================
  // 3. Chained Scheduled Bundles (Animation)
  // =====================
  console.log('\n--- 3. Chained Scheduled Bundles (Animation) ---');
  console.log('Creating a 5-step fade animation...');

  const animationStart = client.time() + 500_000; // Start in 0.5s
  const stepDuration = 200_000; // 200ms per step

  // Schedule 5 brightness steps
  for (let i = 0; i <= 5; i++) {
    const brightness = i / 5;
    const executeTime = animationStart + (i * stepDuration);

    client.bundle([
      { set: ['/show/animation/brightness', brightness] },
      { set: ['/show/animation/step', i] }
    ], { at: executeTime });
  }

  console.log('Animation scheduled! Watching...');
  await sleep(2000);

  // A scheduled bundle cannot be cancelled once it is sent: the client has no
  // call for it. To change plans, send another bundle for the same addresses.

  // =====================
  // 4. Mixed Bundle with Events and Params
  // =====================
  console.log('\n--- 4. Mixed Bundle with Events and Params ---');

  client.bundle([
    // Params (stateful)
    { set: ['/show/cue/current', 'intro'] },
    { set: ['/show/cue/progress', 0] },

    // Events (one-shot triggers)
    { emit: ['/show/cue/started', { name: 'intro' }] },
    { emit: ['/show/log/entry', { msg: 'Cue started', level: 'info' }] }
  ]);
  console.log('Mixed bundle sent!');

  await sleep(500);

  // =====================
  // 5. Reading the Result Back
  // =====================
  console.log('\n--- 5. Reading the Result Back ---');

  // The params a bundle sets are ordinary params. get() resolves to the value
  // itself. (A bundle cannot be made conditional on a param's revision: the
  // client has no call for that.)
  const cue = await client.get('/show/cue/current');
  const brightness = await client.get('/show/animation/brightness');
  console.log(`Current cue: ${cue}`);
  console.log(`Final animation brightness: ${brightness}`);

  await sleep(500);

  client.close();
  watcher.close();
  console.log('\n=== Bundle demos complete ===');
}

main().catch(console.error);

/**
 * CLASP Late Joiner Synchronization Example
 *
 * Demonstrates how late-joining clients receive current state:
 * - Automatic snapshot on subscribe
 * - Selective sync based on subscription patterns
 * - Revision tracking for conflict detection
 *
 * This is a key differentiator from OSC, which has no state sync.
 *
 * When you subscribe, the router sends the current value of every matching
 * param. Those values reach your callback with a third argument, `meta`,
 * that holds the param's `revision`. Changes that arrive later (live) come
 * without `meta`, so `meta` is also how you tell the snapshot from live
 * updates.
 *
 * All addresses here are under /home, so the counts below stay the same even
 * when the router holds other state.
 *
 * Usage:
 *   node late-joiner.js
 */

import { Clasp } from '@clasp-to/core';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  console.log('=== CLASP Late Joiner Synchronization Example ===\n');

  // =====================
  // Setup: Initialize state with first client
  // =====================
  console.log('--- Setup: Initializing State ---');

  const initializer = new Clasp(CLASP_URL, { name: 'State Initializer' });
  await initializer.connect();

  // Set up initial state
  console.log('Setting up initial state...\n');

  initializer.set('/home/lights/living-room/brightness', 0.8);
  initializer.set('/home/lights/living-room/color', { r: 255, g: 240, b: 220 });
  initializer.set('/home/lights/kitchen/brightness', 1.0);
  initializer.set('/home/lights/bedroom/brightness', 0.3);

  initializer.set('/home/audio/master/volume', 0.65);
  initializer.set('/home/audio/master/mute', false);
  initializer.set('/home/audio/channel/1/volume', 0.8);
  initializer.set('/home/audio/channel/2/volume', 0.7);

  initializer.set('/home/scene/active', 'evening');
  initializer.set('/home/scene/last-change', Date.now());

  // set() does not wait for the router, so give it a moment to take them all
  await sleep(200);

  console.log('Initial state created with 10 params');
  console.log('Disconnecting initializer...\n');
  initializer.close();

  // Wait a moment to simulate real-world scenario
  await sleep(500);

  // =====================
  // 1. Late Joiner - Full Wildcard
  // =====================
  console.log('--- 1. Late Joiner with Full Wildcard ---');

  const lateJoiner1 = new Clasp(CLASP_URL, { name: 'Late Joiner 1' });
  await lateJoiner1.connect();

  console.log('New client connected. Subscribing to /home/**...\n');

  let snapshotCount = 0;

  // When subscribing, we'll receive a SNAPSHOT with all matching state
  lateJoiner1.on('/home/**', (value, address, meta) => {
    snapshotCount++;
    console.log(`  [SNAPSHOT] ${address} = ${JSON.stringify(value)} (rev: ${meta?.revision})`);
  });

  // Wait for snapshot to complete
  await sleep(300);
  console.log(`\nReceived ${snapshotCount} params in snapshot`);

  lateJoiner1.close();

  // =====================
  // 2. Late Joiner - Selective Subscription
  // =====================
  console.log('\n--- 2. Late Joiner with Selective Subscription ---');

  const lateJoiner2 = new Clasp(CLASP_URL, { name: 'Late Joiner 2 (Lights Only)' });
  await lateJoiner2.connect();

  console.log('Subscribing to /home/lights/** only...\n');

  let lightsCount = 0;
  lateJoiner2.on('/home/lights/**', (value, address) => {
    lightsCount++;
    console.log(`  [SNAPSHOT] ${address} = ${JSON.stringify(value)}`);
  });

  await sleep(200);
  console.log(`\nReceived ${lightsCount} light params (audio/scene excluded)`);

  lateJoiner2.close();

  // =====================
  // 3. Late Joiner - Multiple Subscriptions
  // =====================
  console.log('\n--- 3. Late Joiner with Multiple Subscriptions ---');

  const lateJoiner3 = new Clasp(CLASP_URL, { name: 'Late Joiner 3 (Multi)' });
  await lateJoiner3.connect();

  console.log('Subscribing to /home/lights/*/brightness and /home/audio/master/*...\n');

  const received = new Set();

  lateJoiner3.on('/home/lights/*/brightness', (value, address) => {
    received.add(address);
    console.log(`  [LIGHTS] ${address} = ${value}`);
  });

  lateJoiner3.on('/home/audio/master/*', (value, address) => {
    received.add(address);
    console.log(`  [AUDIO] ${address} = ${JSON.stringify(value)}`);
  });

  await sleep(200);
  console.log(`\nReceived ${received.size} params matching patterns`);

  lateJoiner3.close();

  // =====================
  // 4. Snapshot with Revisions
  // =====================
  console.log('\n--- 4. Tracking Revisions ---');

  const revisionTracker = new Clasp(CLASP_URL, { name: 'Revision Tracker' });
  await revisionTracker.connect();

  console.log('Tracking revisions for conflict detection...\n');

  const revisions = new Map();

  revisionTracker.on('/home/lights/**', (value, address, meta) => {
    // Only the snapshot carries a revision
    if (meta) {
      revisions.set(address, { value, revision: meta.revision });
    }
  });

  await sleep(200);

  console.log('Current state with revisions:');
  revisions.forEach((data, address) => {
    console.log(`  ${address}: rev=${data.revision}`);
  });

  // The client has no conditional write ("set only if still at revision N"),
  // but a revision still shows whether a value moved since you last looked.
  console.log('\nAnother client changes the living room brightness...');

  const livingRoom = '/home/lights/living-room/brightness';
  const before = revisions.get(livingRoom).revision;

  const otherWriter = new Clasp(CLASP_URL, { name: 'Other Writer' });
  await otherWriter.connect();
  otherWriter.set(livingRoom, 0.5);
  await sleep(200);

  // Subscribing again gets a fresh snapshot with the current revision
  let after;
  revisionTracker.on(livingRoom, (value, address, meta) => {
    if (meta) after = meta.revision;
  });
  await sleep(200);

  console.log(`  ${livingRoom}: rev=${before} -> rev=${after}`);
  if (after > before) {
    console.log('Revision moved - someone else modified it, so our copy was stale');
  } else {
    console.log('Revision unchanged - our copy is still current');
  }

  otherWriter.close();
  revisionTracker.close();

  // =====================
  // 5. Instant Sync Demo
  // =====================
  console.log('\n--- 5. Instant Sync Demo (OSC vs CLASP) ---');

  // Simulate what happens with OSC (no state)
  console.log('\nWith OSC (stateless):');
  console.log('  - Client connects');
  console.log('  - Client waits for someone to send updates...');
  console.log('  - Minutes pass with no data');
  console.log('  - Finally someone moves a fader');
  console.log('  - Client sees ONE value');

  console.log('\nWith CLASP (stateful):');
  console.log('  - Client connects');
  console.log('  - Subscribes to patterns');
  console.log('  - IMMEDIATELY receives ALL current values');
  console.log('  - Ready to work in milliseconds');

  // Demonstrate this
  const demonstrator = new Clasp(CLASP_URL, { name: 'Instant Sync Demo' });
  await demonstrator.connect();

  const startTime = Date.now();
  let syncComplete = false;
  let receivedCount = 0;

  demonstrator.on('/home/**', () => {
    receivedCount++;
    if (!syncComplete && receivedCount >= 5) {
      syncComplete = true;
      const elapsed = Date.now() - startTime;
      console.log(`\n  CLASP: Received ${receivedCount} params in ${elapsed}ms after subscribing!`);
    }
  });

  await sleep(300);

  demonstrator.close();

  console.log('\n=== Late joiner demo complete ===');
  console.log('\nKey takeaway: Unlike OSC, CLASP clients get current state immediately.');
  console.log('This is essential for:');
  console.log('  - Show control (know current cue/scene)');
  console.log('  - Lighting (see current levels)');
  console.log('  - Audio mixing (see current fader positions)');
  console.log('  - Any application where state matters');
}

main().catch(console.error);

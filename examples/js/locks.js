/**
 * CLASP Locks Example
 *
 * Demonstrates exclusive control of a param:
 * - Take and release a lock with set(..., { lock: true }) and { unlock: true }
 * - What another client sees when it writes to a locked param
 * - A lock ends when its holder disconnects
 * - Writing only if nobody else has, with { revision }
 *
 * A lock covers one address, not what is under it, and it has no timeout: it
 * lasts until its holder unlocks it or leaves.
 *
 * Usage:
 *   node locks.js
 */

import { Clasp } from '@clasp-to/core';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A refused write does not throw. The router answers with an ERROR, which the
// client logs and keeps for getLastError(). Returns null if the write stood.
async function tryWrite(client, address, value, options) {
  client.clearError();
  client.set(address, value, options);
  await sleep(150);
  return client.getLastError();
}

function report(who, what, error) {
  console.log(`${who}: ${what} -> ${error ? `refused (${error.code} ${error.message})` : 'OK'}`);
}

async function main() {
  console.log('=== CLASP Locks Example ===\n');

  const operator = await Clasp.builder(CLASP_URL).withName('Operator').connect();
  const assistant = await Clasp.builder(CLASP_URL).withName('Assistant').connect();

  console.log('--- 1. Lock and unlock ---');
  const spot = '/stage/spotlight';
  report('Operator', 'set 0.8 and lock', await tryWrite(operator, spot, 0.8, { lock: true }));
  report('Assistant', 'set 0.5', await tryWrite(assistant, spot, 0.5));
  report('Operator', 'set 0.9 (the holder can write)', await tryWrite(operator, spot, 0.9));
  report('Operator', 'set 0.9 and unlock', await tryWrite(operator, spot, 0.9, { unlock: true }));
  report('Assistant', 'set 0.5', await tryWrite(assistant, spot, 0.5));
  console.log('Value now:', await operator.get(spot));

  console.log('\n--- 2. Two clients want the same lock ---');
  const master = '/mixer/master';
  report('Operator', 'lock', await tryWrite(operator, master, 0.7, { lock: true }));
  report('Assistant', 'lock', await tryWrite(assistant, master, 0.1, { lock: true }));

  console.log('\n--- 3. The holder leaves ---');
  operator.close();
  await sleep(300);
  report('Assistant', 'lock, after the operator left', await tryWrite(assistant, master, 0.1, { lock: true }));
  await tryWrite(assistant, master, 0.1, { unlock: true });

  console.log('\n--- 4. Write only if nobody else has ---');
  const scene = '/show/scene';
  await tryWrite(assistant, scene, 'intro');
  let revision;
  const stop = assistant.on(scene, (value, address, meta) => {
    revision = meta?.revision;
  });
  await sleep(150);
  stop();
  report('Assistant', `set at revision ${revision}`, await tryWrite(assistant, scene, 'act 1', { revision }));
  report('Assistant', `set at revision ${revision} again`, await tryWrite(assistant, scene, 'act 2', { revision }));

  assistant.close();
  console.log('\n=== Locks demo complete ===');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});

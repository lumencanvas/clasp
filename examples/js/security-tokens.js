/**
 * CLASP Security & Capability Tokens Example
 *
 * Demonstrates authentication and authorization using CPSK tokens.
 * Shows how to:
 * - Connect with a capability token
 * - Use scoped permissions (read/write/admin)
 * - Handle unauthorized access attempts
 *
 * The token goes in when you connect, and the client keeps it for that
 * connection. To change what a client may do, connect again with another
 * token.
 *
 * Usage:
 *   # tokens.txt has one token per line, then its scopes separated by commas:
 *   #   cpsk_read_only_demo_token read:/**
 *   #   cpsk_lights_control_demo_token read:/**,write:/lights/**
 *   #   cpsk_admin_demo_token admin:/**
 *
 *   # Start a router that requires tokens
 *   cargo run -p clasp-router-server -- --auth-mode authenticated \
 *     --token-file tokens.txt --listen 127.0.0.1:7330
 *
 *   # Run the example (use READ_TOKEN, LIGHTS_TOKEN and ADMIN_TOKEN to
 *   # pass your own tokens instead of the demo ones above)
 *   node security-tokens.js
 */

import { Clasp } from '@clasp-to/core';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

// Example tokens with different scopes (in production, use tokens your router issued)
const TOKENS = {
  readOnly: process.env.READ_TOKEN || 'cpsk_read_only_demo_token',
  lightsControl: process.env.LIGHTS_TOKEN || 'cpsk_lights_control_demo_token',
  admin: process.env.ADMIN_TOKEN || 'cpsk_admin_demo_token'
};

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Connect with a token. If the router refuses it, connect() throws, and the
// builder closes the client so it does not keep retrying with a bad token.
function connectWith(token, name) {
  return Clasp.builder(CLASP_URL).withName(name).withToken(token).connect();
}

// A refused write does not throw. The router answers with an ERROR message,
// which the client keeps for getLastError() (and also logs). So: send, give
// the router a moment, and look for an error. Returns null if none came.
async function tryWrite(client, write) {
  client.clearError();
  write();
  await sleep(200);
  return client.getLastError();
}

async function demonstrateReadOnlyAccess() {
  console.log('\n=== Read-Only Token Demo ===');
  console.log('Scope: read:/**');

  try {
    // Connect with read-only token
    const client = await connectWith(TOKENS.readOnly, 'Read-Only Client');
    console.log('Connected with read-only token');

    // Subscribe works (we have read access)
    client.on('/lights/**', (value, address) => {
      console.log(`[READ] ${address} = ${value}`);
    });
    console.log('Subscribed to /lights/** - OK');

    // Try to write (should fail)
    const denied = await tryWrite(client, () => client.set('/lights/1/brightness', 0.5));
    if (denied) {
      console.log(`Write denied as expected: ${denied.code} ${denied.message}`);
    } else {
      console.log('Write succeeded - UNEXPECTED!');
    }

    client.close();
  } catch (err) {
    console.error('Connection failed:', err.message);
  }
}

async function demonstrateScopedWrite() {
  console.log('\n=== Scoped Write Token Demo ===');
  console.log('Scope: read:/**,write:/lights/**');

  try {
    const client = await connectWith(TOKENS.lightsControl, 'Lights Controller');
    console.log('Connected with lights control token');

    // Read from anywhere
    client.on('/sensors/**', (value, address) => {
      console.log(`[READ] ${address} = ${value}`);
    });
    console.log('Subscribed to /sensors/** - OK');

    // Write to lights namespace (allowed)
    let error = await tryWrite(client, () => client.set('/lights/living-room/brightness', 0.75));
    console.log(error ? `Write refused: ${error.code}` : 'Set /lights/living-room/brightness = 0.75 - OK');

    error = await tryWrite(client, () => client.set('/lights/kitchen/color', { r: 255, g: 200, b: 150 }));
    console.log(error ? `Write refused: ${error.code}` : 'Set /lights/kitchen/color - OK');

    // Try to write outside allowed namespace (should fail)
    const denied = await tryWrite(client, () => client.set('/audio/master/volume', 0.8));
    if (denied) {
      console.log(`Write to /audio denied as expected: ${denied.code} ${denied.message}`);
    } else {
      console.log('Write to /audio succeeded - UNEXPECTED!');
    }

    client.close();
  } catch (err) {
    console.error('Connection failed:', err.message);
  }
}

async function demonstrateAdminAccess() {
  console.log('\n=== Admin Token Demo ===');
  console.log('Scope: admin:/**');

  try {
    const client = await connectWith(TOKENS.admin, 'Admin Client');
    console.log('Connected with admin token');

    // Admin can read everything
    client.on('/**', (value, address) => {
      console.log(`[ADMIN READ] ${address} = ${JSON.stringify(value)}`);
    });
    console.log('Subscribed to /** - OK');

    // Admin can write everywhere
    const writeError = await tryWrite(client, () => {
      client.set('/lights/1/brightness', 1.0);
      client.set('/audio/master/volume', 0.7);
      client.set('/system/config/debug', true);
    });
    console.log(writeError ? `Write refused: ${writeError.code}` : 'Admin writes to all namespaces - OK');

    // Admin can emit events
    const emitError = await tryWrite(client, () => {
      client.emit('/system/admin/action', { action: 'test', by: 'admin' });
    });
    console.log(emitError ? `Event refused: ${emitError.code}` : 'Admin event emission - OK');

    client.close();
  } catch (err) {
    console.error('Connection failed:', err.message);
  }
}

async function demonstrateTokenChange() {
  console.log('\n=== Changing Tokens Demo ===');

  try {
    let client = await connectWith(TOKENS.readOnly, 'Upgradable Client');
    console.log('Connected with initial token (read-only)');

    const denied = await tryWrite(client, () => client.set('/lights/upgraded/brightness', 0.5));
    console.log(denied ? `Write before upgrade denied: ${denied.code}` : 'Write before upgrade - UNEXPECTED!');

    // The client has no call to swap its token on a live connection, so
    // upgrading means connecting again with the more permissive token.
    console.log('Upgrading: reconnecting with a different token...');
    client.close();
    client = await connectWith(TOKENS.lightsControl, 'Upgraded Client');
    console.log('Connected with lights control token');

    // Now writes to lights should work
    const error = await tryWrite(client, () => client.set('/lights/upgraded/brightness', 0.5));
    console.log(error ? `Write after upgrade refused: ${error.code}` : 'Write after upgrade - OK');

    client.close();
  } catch (err) {
    console.error('Token change failed:', err.message);
  }
}

async function demonstrateBadToken() {
  console.log('\n=== Bad Token Demo ===');

  try {
    const client = await connectWith('cpsk_not_a_real_token', 'Intruder');
    console.log('Connected with a bad token - UNEXPECTED!');
    client.close();
  } catch (err) {
    // connect() rejects with the router's reason
    console.log(`Connection refused as expected: ${err.message}`);
  }
}

async function main() {
  console.log('=== CLASP Security & Tokens Example ===');
  console.log(`Server: ${CLASP_URL}`);

  // Check if server requires authentication: connect with no token
  try {
    const testClient = await Clasp.builder(CLASP_URL).withName('Test').connect();
    console.log('\nNote: Server is in OPEN mode (no authentication required)');
    console.log('Run the router with --auth-mode authenticated to test authentication.');
    testClient.close();
    return;
  } catch (err) {
    // The router refuses a missing token with ERROR 300
    if (/CLASP error 30[02]/.test(err.message)) {
      console.log(`\nServer requires authentication (${err.message}) - proceeding with demos`);
    } else {
      throw err;
    }
  }

  await demonstrateReadOnlyAccess();
  await demonstrateScopedWrite();
  await demonstrateAdminAccess();
  await demonstrateTokenChange();
  await demonstrateBadToken();

  console.log('\n=== All security demos complete ===');
}

main().catch(console.error);

import { describe, it, expect, afterAll } from 'vitest';
import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdtempSync } from 'node:fs';
import { createServer, connect as tcpConnect } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { Clasp } from '../src/client';
import { decode, encode } from '../src/codec';
import type { HelloMessage, Message } from '../src/types';

/** A client whose socket is a stub, so messages can be fed in directly. */
function harness() {
  const client = new Clasp('ws://unused', { reconnect: false });
  const sent: Message[] = [];
  const internals = client as unknown as {
    ws: unknown;
    handleMessage(m: Message): void;
    sendHello(): void;
    lastError: unknown;
  };
  internals.ws = {
    readyState: WebSocket.OPEN,
    send: (frame: Uint8Array) => sent.push(decode(frame)),
    close() {},
  };
  return { client, sent, internals, receive: (m: Message) => internals.handleMessage(m) };
}

describe('GET on an address with no value', () => {
  it('asks for the reply in HELLO, in bit 0x01 of the feature byte', () => {
    const h = harness();
    h.internals.sendHello();
    const hello = h.sent[0] as HelloMessage;
    expect(hello.features).toContain('notfound');

    const bytes = encode({ ...hello, features: ['param', 'notfound'] });
    // Frame header (4 bytes), then HELLO type, version, feature byte.
    expect(bytes[6]).toBe(0x80 | 0x01);
    expect((decode(bytes) as HelloMessage).features).toEqual(['param', 'notfound']);
  });

  it('fails the GET at once on ERROR 201 and records no error', async () => {
    const h = harness();
    const pending = h.client.get('/nothing/here');
    h.receive({ type: 'ERROR', code: 201, message: 'No value', address: '/nothing/here' });
    await expect(pending).rejects.toThrow('No value at /nothing/here');
    expect(h.internals.lastError).toBeNull();
  });

  it('gives undefined from getOptional, and a value when there is one', async () => {
    const h = harness();
    const missing = h.client.getOptional('/a');
    const present = h.client.getOptional('/b');
    h.receive({ type: 'ERROR', code: 201, message: 'No value', address: '/a' });
    h.receive({ type: 'SNAPSHOT', params: [{ address: '/b', value: 2, revision: 1 }] });
    await expect(missing).resolves.toBeUndefined();
    await expect(present).resolves.toBe(2);
  });

  it('still records other errors', () => {
    const h = harness();
    const quiet = console.error;
    console.error = () => {};
    try {
      h.receive({ type: 'ERROR', code: 301, message: 'denied', address: '/x' });
    } finally {
      console.error = quiet;
    }
    expect(h.internals.lastError).not.toBeNull();
  });
});

// End to end against the relay binary, when it has been built
// (cargo build in deploy/relay). Set CLASP_RELAY_BIN to use another one.
const RELAY_BIN =
  process.env.CLASP_RELAY_BIN ??
  resolve(__dirname, '../../../../../deploy/relay/target/debug/clasp-relay');

async function freePort(): Promise<number> {
  return new Promise((done) => {
    const server = createServer();
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as { port: number };
      server.close(() => done(port));
    });
  });
}

async function portOpen(port: number, ms = 20_000): Promise<boolean> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    const open = await new Promise<boolean>((done) => {
      const socket = tcpConnect(port, '127.0.0.1');
      socket.on('connect', () => {
        socket.destroy();
        done(true);
      });
      socket.on('error', () => {
        socket.destroy();
        done(false);
      });
    });
    if (open) return true;
    await new Promise((r) => setTimeout(r, 50));
  }
  return false;
}

describe.skipIf(!existsSync(RELAY_BIN))('GET on an address with no value, against the relay', () => {
  let relay: ChildProcess | undefined;
  afterAll(() => relay?.kill());

  it('fails at once instead of after the timeout', async () => {
    const port = await freePort();
    relay = spawn(RELAY_BIN, ['--host', '127.0.0.1', '--ws-port', String(port)], {
      cwd: mkdtempSync(join(tmpdir(), 'clasp-getmiss-')),
      stdio: 'ignore',
    });
    expect(await portOpen(port)).toBe(true);

    const client = new Clasp(`ws://127.0.0.1:${port}`, { reconnect: false });
    await client.connect();
    const started = Date.now();
    await expect(client.get('/nothing/here')).rejects.toThrow('No value at /nothing/here');
    expect(await client.getOptional('/nothing/here')).toBeUndefined();
    expect(Date.now() - started).toBeLessThan(2000);
    client.close();
  });
});

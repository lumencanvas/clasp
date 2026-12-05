import { describe, it, expect, afterAll } from 'vitest';
import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdtempSync } from 'node:fs';
import { createServer, connect as tcpConnect } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { Clasp } from '../src/client';
import { decode, RESUME_FROM_PRESENT } from '../src/codec';
import type { Message, PublishMessage, Value } from '../src/types';

/** A client whose socket is a stub, so messages can be fed in directly. */
function harness() {
  const client = new Clasp('ws://unused', { reconnect: false });
  const sent: Message[] = [];
  const internals = client as unknown as {
    ws: unknown;
    handleMessage(m: Message): void;
    resubscribeAll(): Promise<void>;
  };
  internals.ws = {
    readyState: WebSocket.OPEN,
    send: (frame: Uint8Array) => sent.push(decode(frame)),
    close() {},
  };
  const seen: string[] = [];
  const record = (tag: string) => (_: Value, address: string) => seen.push(`${tag} ${address}`);
  const publish = (address: string): PublishMessage => ({
    type: 'PUBLISH',
    address,
    signal: 'event',
    value: 1,
  });
  return {
    client,
    sent,
    seen,
    record,
    receive: (m: Message) => internals.handleMessage(m),
    logged: (seq: number, address: string) =>
      internals.handleMessage({ type: 'LOGGED', seq, publish: publish(address) }),
    ack: (id: number, address: string, revision: number) =>
      internals.handleMessage({ type: 'ACK', address, revision, correlationId: id }),
    publish,
    resubscribe: () => internals.resubscribeAll(),
  };
}

describe('Resumable subscriptions', () => {
  it('asks to start from the present unless given a cursor', () => {
    const h = harness();
    h.client.subscribeResumable('/chat/**', h.record('a'));
    h.client.subscribeResumable('/chat/**', h.record('b'), { after: 41 });
    const resumes = h.sent.map((m) => (m.type === 'SUBSCRIBE' ? m.options?.resume : undefined));
    expect(resumes).toEqual([RESUME_FROM_PRESENT, 41]);
  });

  it('drops events at or below the cursor', () => {
    const h = harness();
    const sub = h.client.subscribeResumable('/chat/**', h.record('a'), { after: 5 });
    h.logged(5, '/chat/a');
    h.logged(6, '/chat/b');
    h.logged(6, '/chat/b');
    h.logged(4, '/chat/c');
    h.logged(7, '/lights/1');
    expect(h.seen).toEqual(['a /chat/b']);
    expect(sub.cursor()).toBe(6);
  });

  it('takes the first sequence when starting from the present', () => {
    const h = harness();
    const sub = h.client.subscribeResumable('/chat/**', h.record('a'));
    expect(sub.cursor()).toBeNull();
    h.logged(40, '/chat/a');
    h.logged(41, '/chat/b');
    expect(h.seen.length).toBe(2);
    expect(sub.cursor()).toBe(41);
  });

  it('moves the cursor forward on the catch-up ACK only', () => {
    const h = harness();
    const sub = h.client.subscribeResumable('/chat/**', h.record('a'));
    h.ack(sub.id, '/chat/**', 30);
    expect(sub.cursor()).toBe(30);
    h.ack(sub.id, '/chat/**', 20);
    h.ack(sub.id, '/other/**', 50);
    h.ack(sub.id + 1, '/chat/**', 50);
    expect(sub.cursor()).toBe(30);
    h.logged(30, '/chat/a');
    expect(h.seen).toEqual([]);
  });

  it('gives a plain subscription each logged event once', () => {
    const h = harness();
    h.client.subscribe('/**', h.record('plain'));
    h.client.subscribeResumable('/chat/**', h.record('live'));
    h.logged(10, '/chat/a');
    h.logged(11, '/chat/b');
    // A second resumable subscription replays from the start.
    h.client.subscribeResumable('/chat/**', h.record('replay'), { after: 0 });
    h.logged(10, '/chat/a');
    h.logged(11, '/chat/b');
    h.logged(12, '/chat/c');
    const of = (tag: string) => h.seen.filter((s) => s.startsWith(`${tag} `));
    expect(of('plain')).toEqual(['plain /chat/a', 'plain /chat/b', 'plain /chat/c']);
    expect(of('live').length).toBe(3);
    expect(of('replay').length).toBe(3);
  });

  it('delivers a plain PUBLISH without touching the cursor', () => {
    const h = harness();
    const sub = h.client.subscribeResumable('/chat/**', h.record('a'), { after: 10 });
    h.receive(h.publish('/chat/a'));
    expect(h.seen).toEqual(['a /chat/a']);
    expect(sub.cursor()).toBe(10);
  });

  it('resubscribes with the cursor after a reconnect', async () => {
    const h = harness();
    h.client.subscribe('/plain/**', h.record('p'));
    const known = h.client.subscribeResumable('/chat/**', h.record('a'));
    h.client.subscribeResumable('/alerts/**', h.record('b'));
    h.logged(77, '/chat/x');
    h.sent.length = 0;
    await h.resubscribe();
    const options = h.sent.map((m) => (m.type === 'SUBSCRIBE' ? m.options : undefined));
    expect(options).toEqual([undefined, { resume: 77 }, { resume: RESUME_FROM_PRESENT }]);
    expect(known.cursor()).toBe(77);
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

async function until(check: () => boolean, ms = 10_000): Promise<boolean> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (check()) return true;
    await new Promise((r) => setTimeout(r, 20));
  }
  return false;
}

describe.skipIf(!existsSync(RELAY_BIN))('Resumable subscriptions against the relay', () => {
  let relay: ChildProcess | undefined;
  afterAll(() => relay?.kill());

  async function startRelay(): Promise<string> {
    const port = await freePort();
    relay = spawn(
      RELAY_BIN,
      ['--host', '127.0.0.1', '--ws-port', String(port), '--replay-pattern', '/chat/**'],
      // An empty directory, so the relay finds no app config.
      { cwd: mkdtempSync(join(tmpdir(), 'clasp-replay-')), stdio: 'ignore' },
    );
    expect(await portOpen(port)).toBe(true);
    return `ws://127.0.0.1:${port}`;
  }

  it('gets the events missed while the connection was down', async () => {
    const url = await startRelay();
    const subscriber = new Clasp(url, { reconnectInterval: 50 });
    await subscriber.connect();
    const got: string[] = [];
    const sub = subscriber.subscribeResumable('/chat/**', (_, address) => got.push(address));
    expect(await until(() => sub.cursor() !== null)).toBe(true);

    const writer = new Clasp(url, { reconnect: false });
    await writer.connect();
    writer.emit('/chat/1', 1);
    expect(await until(() => got.length === 1)).toBe(true);

    // Drop the socket without close(), so the client reconnects itself.
    const internals = subscriber as unknown as { ws: WebSocket | null };
    internals.ws?.close();
    expect(await until(() => !subscriber.connected)).toBe(true);
    writer.emit('/chat/2', 2);
    writer.emit('/lights/1', 0);
    writer.emit('/chat/3', 3);

    expect(await until(() => got.length === 3)).toBe(true);
    await new Promise((r) => setTimeout(r, 100));
    expect(got).toEqual(['/chat/1', '/chat/2', '/chat/3']);
    expect(subscriber.getLastError()).toBeNull();

    // A saved cursor picks up in a new client.
    const later = new Clasp(url, { reconnect: false });
    await later.connect();
    const replayed: string[] = [];
    later.subscribeResumable('/chat/**', (_, address) => replayed.push(address), {
      after: sub.cursor()! - 1,
    });
    expect(await until(() => replayed.length === 1)).toBe(true);
    expect(replayed).toEqual(['/chat/3']);

    for (const c of [subscriber, writer, later]) c.close();
  });
});

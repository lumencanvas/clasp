import { describe, it, expect, afterAll } from 'vitest';
import type { ChildProcess } from 'node:child_process';
import { Clasp } from '../src/client';
import { decode, encode, encodeMessageBinary } from '../src/codec';
import type { GetMessage, Message, SnapshotMessage, WelcomeMessage } from '../src/types';
import { RELAY_BUILT, spawnRelay } from './relay';

/** A client whose socket is a stub, so messages can be fed in directly. */
function harness(features: string[], reconnectInterval?: number) {
  const client = new Clasp('ws://unused', { reconnect: false, reconnectInterval });
  const sent: Message[] = [];
  const internals = client as unknown as {
    ws: unknown;
    handleMessage(m: Message): void;
    connect(): Promise<void>;
    scheduleReconnect(): void;
  };
  internals.ws = {
    readyState: WebSocket.OPEN,
    send: (frame: Uint8Array) => sent.push(decode(frame)),
    close() {},
  };
  const receive = (m: Message) => internals.handleMessage(m);
  receive({ type: 'WELCOME', version: 1, session: 's', name: 'r', features, time: 0 });
  const gets = () => sent.filter((m): m is GetMessage => m.type === 'GET');
  return { client, receive, gets, internals };
}

function snapshot(value: number, correlationId?: number): SnapshotMessage {
  const params = [{ address: '/x', value, revision: value }];
  return correlationId === undefined
    ? { type: 'SNAPSHOT', params }
    : { type: 'SNAPSHOT', params, correlationId };
}

describe('GET correlation on the wire', () => {
  it('encodes a GET without an id as 4.5 does, and one with an id after it', () => {
    expect([...encodeMessageBinary({ type: 'GET', address: '/a' })]).toEqual([0x22, 0, 2, 0x2f, 0x61]);
    const withId = encodeMessageBinary({ type: 'GET', address: '/a', correlationId: 0x01020304 });
    expect([...withId.subarray(5)]).toEqual([0x01, 1, 2, 3, 4]);
    expect(decode(encode({ type: 'GET', address: '/a', correlationId: 7 }))).toEqual({
      type: 'GET',
      address: '/a',
      correlationId: 7,
    });
  });

  it('round-trips a SNAPSHOT with and without an id', () => {
    expect(decode(encode(snapshot(1, 9)))).toMatchObject({ correlationId: 9 });
    expect(decode(encode(snapshot(1)))).not.toHaveProperty('correlationId');
  });

  it('carries getid in bit 0x01 of the WELCOME feature byte', () => {
    const welcome: WelcomeMessage = {
      type: 'WELCOME', version: 1, session: 's', name: 'r', features: ['param', 'getid'], time: 0,
    };
    const bytes = encode(welcome);
    // Frame header (4 bytes), then WELCOME type, version, feature byte.
    expect(bytes[6]).toBe(0x80 | 0x01);
    expect((decode(bytes) as WelcomeMessage).features).toEqual(['param', 'getid']);
  });
});

describe('a GET ends with its own reply', () => {
  it('ignores a snapshot that is not its reply', async () => {
    const h = harness(['param', 'getid']);
    const value = h.client.get('/x');
    const id = h.gets()[0].correlationId;
    expect(id).toBeDefined();
    h.receive(snapshot(1));
    h.receive(snapshot(1, id! + 1));
    h.receive(snapshot(2, id));
    await expect(value).resolves.toBe(2);
  });

  it('gives concurrent GETs of one address each their own reply', async () => {
    const h = harness(['param', 'getid']);
    const a = h.client.get('/x');
    const b = h.client.get('/x');
    const [idA, idB] = h.gets().map((g) => g.correlationId!);
    h.receive(snapshot(20, idB));
    h.receive(snapshot(10, idA));
    await expect(a).resolves.toBe(10);
    await expect(b).resolves.toBe(20);
  });

  it('rejects at once when the router refuses it', async () => {
    const h = harness(['param', 'getid']);
    const value = h.client.get('/x');
    const id = h.gets()[0].correlationId;
    const quiet = console.error;
    console.error = () => {};
    try {
      h.receive({ type: 'ERROR', code: 301, message: 'denied', address: '/x', correlationId: id });
    } finally {
      console.error = quiet;
    }
    await expect(value).rejects.toThrow('GET /x refused (301): denied');
  });

  it('ends with ERROR 201 carrying its id', async () => {
    const h = harness(['param', 'getid']);
    const value = h.client.getOptional('/x');
    const id = h.gets()[0].correlationId;
    h.receive({ type: 'ERROR', code: 201, message: 'none', address: '/x', correlationId: id });
    await expect(value).resolves.toBeUndefined();
  });

  it('is asked again, under the same id, after a reconnect', async () => {
    const h = harness(['param', 'getid'], 1);
    const value = h.client.get('/x');
    const id = h.gets()[0].correlationId;
    // The reconnect: a new connection (stubbed), then what it sends again.
    h.internals.connect = async () => {};
    h.internals.scheduleReconnect();
    await new Promise((r) => setTimeout(r, 20));
    expect(h.gets().map((g) => g.correlationId)).toEqual([id, id]);
    h.receive(snapshot(4, id));
    await expect(value).resolves.toBe(4);
  });

  it('carries no id to a router without getid, and takes the next entry', async () => {
    const h = harness(['param']);
    const a = h.client.get('/x');
    const b = h.client.get('/x');
    expect(h.gets().map((g) => g.correlationId)).toEqual([undefined, undefined]);
    h.receive(snapshot(5));
    await expect(a).resolves.toBe(5);
    await expect(b).resolves.toBe(5);
  });
});

describe.skipIf(!RELAY_BUILT)('GET correlation against the relay', () => {
  let relay: ChildProcess | undefined;
  afterAll(() => relay?.kill());

  it('answers each GET with its own reply', async () => {
    const started = await spawnRelay();
    relay = started.relay;
    const client = new Clasp(started.url, { reconnect: false });
    await client.connect();
    const internals = client as unknown as { pendingGets: { correlated: boolean } };
    expect(internals.pendingGets.correlated).toBe(true);

    client.set('/getid/x', 1);
    expect(await client.get('/getid/x')).toBe(1);
    client.set('/getid/x', 2);
    const values = await Promise.all([client.get('/getid/x'), client.get('/getid/x')]);
    expect(values).toEqual([2, 2]);
    client.close();
  });
});

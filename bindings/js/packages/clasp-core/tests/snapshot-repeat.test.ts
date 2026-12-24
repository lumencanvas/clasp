import { describe, it, expect, afterAll } from 'vitest';
import type { ChildProcess } from 'node:child_process';
import { Clasp } from '../src/client';
import type { Message, ParamValue, Value } from '../src/types';
import { RELAY_BUILT, spawnRelay, until } from './relay';

/** A client whose socket is a stub, so messages can be fed in directly. */
function harness() {
  const client = new Clasp('ws://unused', { reconnect: false });
  const internals = client as unknown as {
    ws: unknown;
    handleMessage(m: Message): void;
  };
  internals.ws = { readyState: WebSocket.OPEN, send() {}, close() {} };
  const seen: string[] = [];
  const record = (tag: string) => (value: Value, address: string) =>
    seen.push(`${tag} ${address}=${JSON.stringify(value)}`);
  const param = (address: string, value: Value, revision: number): ParamValue => ({
    address,
    value,
    revision,
  });
  return {
    client,
    seen,
    record,
    snapshot: (...params: ParamValue[]) => internals.handleMessage({ type: 'SNAPSHOT', params }),
    set: (address: string, value: Value, revision: number) =>
      internals.handleMessage({ type: 'SET', address, value, revision }),
    param,
  };
}

describe('Snapshots that repeat held values', () => {
  it('still notifies the other subscriptions when a callback throws', () => {
    const h = harness();
    const errors: string[] = [];
    h.client.onError((e) => errors.push(e.message));
    h.client.subscribe('/a/**', () => {
      throw new Error('boom');
    });
    h.client.subscribe('/a/x', h.record('b'));
    h.snapshot(h.param('/a/x', 1, 3));
    h.snapshot(h.param('/a/x', 1, 3));
    expect(h.seen).toEqual(['b /a/x=1']);
    expect(errors).toEqual(['boom']);
  });

  it('gives a subscription made in a callback the value once', () => {
    const h = harness();
    h.client.subscribe('/a/**', () => {
      if (h.seen.length === 0) h.client.subscribe('/a/x', h.record('inner'));
      h.seen.push('outer');
    });
    h.snapshot(h.param('/a/x', 1, 3));
    // The inner subscription's own snapshot.
    h.snapshot(h.param('/a/x', 1, 3));
    expect(h.seen).toEqual(['outer', 'inner /a/x=1']);
  });

  it('gives a subscription made before the connect snapshot each value once', () => {
    const h = harness();
    h.client.subscribe('/a/**', h.record('a'));
    // The snapshot after WELCOME, then the one the SUBSCRIBE gets.
    h.snapshot(h.param('/a/x', 1, 3));
    h.snapshot(h.param('/a/x', 1, 3));
    expect(h.seen).toEqual(['a /a/x=1']);
  });

  it('gives a new subscription the values an older one already had', () => {
    const h = harness();
    h.client.subscribe('/a/**', h.record('a'));
    h.set('/a/x', 1, 3);
    h.client.subscribe('/a/x', h.record('b'));
    h.snapshot(h.param('/a/x', 1, 3));
    expect(h.seen).toEqual(['a /a/x=1', 'b /a/x=1']);
  });

  it('does not repeat a value to a new subscription that was given it', () => {
    const h = harness();
    h.client.subscribe('/a/**', h.record('a'));
    h.snapshot(h.param('/a/x', 1, 3));
    h.client.subscribe('/a/x', h.record('b'));
    h.snapshot(h.param('/a/x', 1, 3));
    h.client.subscribe('/a/*', h.record('c'));
    h.snapshot(h.param('/a/x', 1, 3));
    expect(h.seen).toEqual(['a /a/x=1', 'b /a/x=1', 'c /a/x=1']);
  });

  it('gives everyone a value with a new revision', () => {
    const h = harness();
    h.client.subscribe('/a/**', h.record('a'));
    h.snapshot(h.param('/a/x', 1, 3));
    h.snapshot(h.param('/a/x', 2, 4));
    // The same value written again, perhaps while the client was away.
    h.snapshot(h.param('/a/x', 2, 5));
    expect(h.seen).toEqual(['a /a/x=1', 'a /a/x=2', 'a /a/x=2']);
  });

  it('gives everyone a different value at the same revision', () => {
    // A router that restarted counts revisions from the start again.
    const h = harness();
    h.client.subscribe('/a/**', h.record('a'));
    h.snapshot(h.param('/a/x', 1, 1));
    h.snapshot(h.param('/a/x', 5, 1));
    expect(h.seen).toEqual(['a /a/x=1', 'a /a/x=5']);
    expect(h.client.cached('/a/x')).toBe(5);
  });

  it('repeats held values once after the WELCOME of a reconnect', () => {
    const h = harness();
    const internals = h.client as unknown as { handleMessage(m: Message): void };
    const welcome = (): Message =>
      ({ type: 'WELCOME', version: 1, session: 's', name: 'r', features: [], time: 0 }) as Message;
    h.client.subscribe('/a/**', h.record('a'));
    h.client.subscribe('/a/x', h.record('b'));
    internals.handleMessage(welcome());
    h.snapshot(h.param('/a/x', 1, 1));
    h.snapshot(h.param('/a/x', 1, 1));
    expect(h.seen).toEqual(['a /a/x=1', 'b /a/x=1']);
    internals.handleMessage(welcome());
    h.snapshot(h.param('/a/x', 1, 1));
    h.snapshot(h.param('/a/x', 1, 1));
    expect(h.seen).toEqual(['a /a/x=1', 'b /a/x=1', 'a /a/x=1', 'b /a/x=1']);
  });

  it('compares maps, lists and bytes by content', () => {
    const h = harness();
    h.client.subscribe('/a/**', h.record('a'));
    const values: Value[] = [{ k: [1, 'two'] }, new Uint8Array([1, 2])];
    h.snapshot(...values.map((v, i) => h.param(`/a/${i}`, v, 1)));
    h.snapshot(
      h.param('/a/0', { k: [1, 'two'] }, 1),
      h.param('/a/1', new Uint8Array([1, 2]), 1),
    );
    expect(h.seen.length).toBe(2);
    h.snapshot(h.param('/a/0', { k: [1, 'three'] }, 1), h.param('/a/1', new Uint8Array([1, 3]), 1));
    expect(h.seen.length).toBe(4);
  });

  it('still resolves a GET from a repeated value', async () => {
    const h = harness();
    h.snapshot(h.param('/a/x', 1, 3));
    const internals = h.client as unknown as { params: Map<string, Value> };
    internals.params.delete('/a/x');
    const pending = h.client.get('/a/x');
    h.snapshot(h.param('/a/x', 1, 3));
    await expect(pending).resolves.toBe(1);
  });
});

describe.skipIf(!RELAY_BUILT)('Snapshots against the relay', () => {
  let relay: ChildProcess | undefined;
  afterAll(() => relay?.kill());

  it('gives each callback each value once per connection, across overlapping subscriptions and a reconnect', async () => {
    const started = await spawnRelay();
    relay = started.relay;
    const writer = new Clasp(started.url, { reconnect: false });
    await writer.connect();
    writer.set('/lights/a', 1);
    writer.set('/lights/b', 2);
    await writer.get('/lights/b');

    const client = new Clasp(started.url, { reconnectInterval: 50 });
    await client.connect();
    const wide: string[] = [];
    const narrow: string[] = [];
    client.subscribe('/lights/**', (value, address) => wide.push(`${address}=${value}`));
    client.subscribe('/lights/a', (value, address) => narrow.push(`${address}=${value}`));
    expect(await until(() => wide.length >= 2 && narrow.length >= 1)).toBe(true);

    // Drop the socket without close(), so the client reconnects itself.
    const internals = client as unknown as { ws: WebSocket | null };
    internals.ws?.close();
    expect(await until(() => !client.connected)).toBe(true);
    expect(await until(() => client.connected)).toBe(true);
    // The reconnect repeats what the client held, once for each callback.
    expect(await until(() => wide.length >= 4 && narrow.length >= 2)).toBe(true);
    writer.set('/lights/b', 3);
    expect(await until(() => wide.length >= 5)).toBe(true);
    await new Promise((r) => setTimeout(r, 200));

    expect([...wide].sort()).toEqual(['/lights/a=1', '/lights/a=1', '/lights/b=2', '/lights/b=2', '/lights/b=3']);
    expect(narrow).toEqual(['/lights/a=1', '/lights/a=1']);
    for (const c of [client, writer]) c.close();
  });
});

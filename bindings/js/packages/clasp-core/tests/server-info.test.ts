import { describe, it, expect } from 'vitest';
import { Clasp } from '../src/client';
import type { Message, ParamValue } from '../src/types';

/** A client whose socket is a stub, so messages can be fed in directly. */
function harness() {
  const client = new Clasp('ws://unused', { reconnect: false });
  const internals = client as unknown as { ws: unknown; handleMessage(m: Message): void };
  internals.ws = { readyState: WebSocket.OPEN, send() {}, close() {} };
  return { client, receive: (m: Message) => internals.handleMessage(m) };
}

describe('the router WELCOME', () => {
  it('is null before connecting, then what the last WELCOME said', () => {
    const h = harness();
    expect(h.client.server).toBeNull();
    h.receive({ type: 'WELCOME', version: 1, session: 's1', name: 'a', features: ['param', 'resume'], time: 0 });
    expect(h.client.server).toEqual({ name: 'a', version: 1, features: ['param', 'resume'] });
    // A reconnect may reach another router.
    h.receive({ type: 'WELCOME', version: 1, session: 's2', name: 'b', features: ['param', 'getid'], time: 0 });
    expect(h.client.server?.name).toBe('b');
    expect(h.client.server?.features).toEqual(['param', 'getid']);
  });
});

describe('callback meta', () => {
  it('carries the revision of a live SET, as of a snapshot value', () => {
    const h = harness();
    const seen: (ParamValue | undefined)[] = [];
    h.client.on('/x', (_value, _address, meta) => seen.push(meta));
    h.receive({ type: 'SNAPSHOT', params: [{ address: '/x', value: 1, revision: 1 }] });
    h.receive({ type: 'SET', address: '/x', value: 2, revision: 2 });
    h.receive({ type: 'SET', address: '/x', value: 3 });
    expect(seen.map((m) => m?.revision)).toEqual([1, 2, undefined]);
    expect(seen[1]).toEqual({ address: '/x', value: 2, revision: 2 });
  });
});

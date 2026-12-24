import { describe, it, expect } from 'vitest';
import { Clasp } from '../src/client';
import { decode } from '../src/codec';
import type { Message } from '../src/types';

/** A client whose socket is a stub, so messages can be fed in directly. */
function harness() {
  const client = new Clasp('ws://unused', { reconnect: false });
  const sent: Message[] = [];
  const internals = client as unknown as { ws: unknown; handleMessage(m: Message): void };
  internals.ws = {
    readyState: WebSocket.OPEN,
    send: (frame: Uint8Array) => sent.push(decode(frame)),
    close() {},
  };
  const snapshot = (address: string, value: number, revision: number) =>
    internals.handleMessage({ type: 'SNAPSHOT', params: [{ address, value, revision }] });
  return { client, sent, snapshot };
}

const gets = (sent: Message[]) => sent.filter((m) => m.type === 'GET').length;

// The router sends changes only to subscribers, so a value cached without a
// subscription (from the snapshot after WELCOME, or an earlier GET) may be
// out of date: GET asks the router for it.
describe('GET and the cache', () => {
  it('asks the router for a value no subscription keeps current', async () => {
    const h = harness();
    h.snapshot('/x', 1, 1); // the snapshot after WELCOME
    const value = h.client.get('/x');
    expect(gets(h.sent)).toBe(1);
    h.snapshot('/x', 2, 2); // the reply
    expect(await value).toBe(2);
  });

  it('answers from the cache while a subscription keeps it current', async () => {
    const h = harness();
    h.client.subscribe('/x', () => {});
    h.snapshot('/x', 1, 1);
    expect(await h.client.get('/x')).toBe(1);
    expect(gets(h.sent)).toBe(0);
  });

  it('asks the router when the only subscription skips small changes', async () => {
    const h = harness();
    h.client.subscribe('/x', () => {}, { epsilon: 0.5 });
    h.snapshot('/x', 1, 1);
    const value = h.client.get('/x');
    expect(gets(h.sent)).toBe(1);
    h.snapshot('/x', 1.1, 2);
    expect(await value).toBe(1.1);
  });
});

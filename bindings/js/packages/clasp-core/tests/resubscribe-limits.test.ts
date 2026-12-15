import { describe, it, expect } from 'vitest';
import { Clasp } from '../src/client';
import { decode } from '../src/codec';
import type { Message, SubscribeMessage } from '../src/types';

/** A client whose socket is a stub, so what it sends can be read. */
function harness() {
  const client = new Clasp('ws://unused', { reconnect: false });
  const sent: Message[] = [];
  const internals = client as unknown as { ws: unknown; resubscribeAll(): Promise<void> };
  internals.ws = {
    readyState: WebSocket.OPEN,
    send: (frame: Uint8Array) => sent.push(decode(frame)),
    close() {},
  };
  return { client, sent, internals };
}

// After a reconnect the router has forgotten the subscriptions, so each is
// sent again, with the limits it asked for the first time.
describe('resubscribing after a reconnect', () => {
  it('sends maxRate and epsilon again', async () => {
    const h = harness();
    h.client.subscribe('/fader/*', () => {}, { maxRate: 30, epsilon: 0.01 });
    h.client.subscribe('/plain/**', () => {});
    h.sent.length = 0;

    await h.internals.resubscribeAll();

    const again = h.sent as SubscribeMessage[];
    expect(again.map((m) => [m.pattern, m.options?.maxRate, m.options?.epsilon])).toEqual([
      ['/fader/*', 30, 0.01],
      ['/plain/**', undefined, undefined],
    ]);
  });
});

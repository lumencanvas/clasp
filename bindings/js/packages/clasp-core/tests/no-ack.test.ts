import { describe, it, expect } from 'vitest';
import { Clasp } from '../src/client';
import { decode, encode } from '../src/codec';
import type { HelloMessage, Message } from '../src/types';

describe('ACKs for SET', () => {
  it('asks the router for none in HELLO, in bit 0x02 of the feature byte', () => {
    const client = new Clasp('ws://unused', { reconnect: false });
    const sent: Message[] = [];
    const internals = client as unknown as { ws: unknown; sendHello(): void };
    internals.ws = {
      readyState: WebSocket.OPEN,
      send: (frame: Uint8Array) => sent.push(decode(frame)),
      close() {},
    };
    internals.sendHello();
    const hello = sent[0] as HelloMessage;
    expect(hello.features).toContain('noack');
    expect(hello.features).toContain('notfound');

    const bytes = encode({ ...hello, features: ['param', 'noack'] });
    // Frame header (4 bytes), then HELLO type, version, feature byte.
    expect(bytes[6]).toBe(0x80 | 0x02);
    expect((decode(bytes) as HelloMessage).features).toEqual(['param', 'noack']);
  });
});

import { describe, it, expect, afterAll } from 'vitest';
import type { ChildProcess } from 'node:child_process';
import { Clasp } from '../src/client';
import { RELAY_BUILT, spawnRelay, until } from './relay';

// Node's WebSocket reports a refused connection with an error event and no
// close event. The client used to schedule its next attempt only on close,
// so one attempt while the relay was down was its last.
describe.skipIf(!RELAY_BUILT)('reconnecting to a relay that is down for a while', () => {
  const relays: ChildProcess[] = [];
  afterAll(() => relays.forEach((r) => r.kill()));

  it('keeps trying until the relay is back, then resubscribes', async () => {
    const first = await spawnRelay();
    relays.push(first.relay);
    const client = new Clasp(first.url, { reconnect: true, reconnectInterval: 50 });
    let attempts = 0;
    client.onReconnect(() => attempts++);
    await client.connect();
    const seen: unknown[] = [];
    client.on('/back', (value) => seen.push(value));

    const gone = new Promise((done) => first.relay.once('exit', done));
    first.relay.kill();
    await gone;
    expect(await until(() => attempts >= 3, 10_000)).toBe(true);

    const second = await spawnRelay([], Number(new URL(first.url).port));
    relays.push(second.relay);
    expect(await until(() => client.connected, 15_000)).toBe(true);
    await new Promise((r) => setTimeout(r, 200));
    client.set('/back', 1);
    expect(await until(() => seen.includes(1))).toBe(true);
    client.close();
  }, 45_000);

  it('retries a first connect that was refused, until closed', async () => {
    const client = new Clasp('ws://127.0.0.1:9', { reconnect: true, reconnectInterval: 20 });
    let attempts = 0;
    client.onReconnect(() => attempts++);
    await expect(client.connect()).rejects.toThrow();
    expect(await until(() => attempts >= 2, 5_000)).toBe(true);
    client.close();
    await new Promise((r) => setTimeout(r, 100));
    const after = attempts;
    await new Promise((r) => setTimeout(r, 300));
    expect(attempts).toBe(after);
  }, 20_000);
});

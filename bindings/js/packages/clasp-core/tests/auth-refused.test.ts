import { describe, it, expect, afterAll } from 'vitest';
import type { ChildProcess } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Clasp } from '../src/client';
import { RELAY_BUILT, spawnRelay, until } from './relay';

// A relay that refuses the token (it restarted and forgot it, or the token
// was revoked) will refuse it again: the client stops retrying and says
// why, instead of reconnecting with it forever.
describe.skipIf(!RELAY_BUILT)('a refused token', () => {
  const relays: ChildProcess[] = [];
  afterAll(() => relays.forEach((r) => r.kill()));

  it('ends reconnecting and reports the refusal', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'clasp-auth-'));
    const authPort = 20000 + Math.floor(Math.random() * 20000);
    const { relay, url } = await spawnRelay([
      '--auth-port', String(authPort),
      '--auth-db', join(dir, 'auth.db'),
      '--no-guest', '--no-register',
    ]);
    relays.push(relay);

    const client = new Clasp(url, { reconnect: true, reconnectInterval: 50, token: 'cpsk_not-a-real-token' });
    const errors: Error[] = [];
    let attempts = 0;
    client.onError((e) => errors.push(e));
    client.onReconnect(() => attempts++);

    await expect(client.connect()).rejects.toThrow(/token/i);
    await new Promise((r) => setTimeout(r, 600));

    expect(attempts).toBe(0);
    expect(client.getLastError()?.code).toBe(300);
    expect(errors.some((e) => /token/i.test(e.message))).toBe(true);
    client.close();
  }, 20_000);

  it('still reconnects after the connection drops', async () => {
    const { relay, url } = await spawnRelay();
    relays.push(relay);
    const client = new Clasp(url, { reconnect: true, reconnectInterval: 50 });
    let attempts = 0;
    client.onReconnect(() => attempts++);
    await client.connect();
    relay.kill();
    expect(await until(() => attempts > 0, 5_000)).toBe(true);
    client.close();
  }, 20_000);
});

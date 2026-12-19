import { describe, it, expect, afterAll, beforeAll } from 'vitest';
import type { ChildProcess } from 'node:child_process';
import { Clasp } from '../src/client';
import { RELAY_BUILT, spawnRelay, until } from './relay';

describe.skipIf(!RELAY_BUILT)('set() with a lock or a revision', () => {
  let relay: ChildProcess;
  let a: Clasp;
  let b: Clasp;
  beforeAll(async () => {
    const started = await spawnRelay();
    relay = started.relay;
    a = new Clasp(started.url, { reconnect: false });
    b = new Clasp(started.url, { reconnect: false });
    await Promise.all([a.connect(), b.connect()]);
  }, 30_000);
  afterAll(() => {
    a?.close();
    b?.close();
    relay?.kill();
  });

  it('refuses another client until the lock is released', async () => {
    a.set('/desk/fader', 1, { lock: true });
    await a.get('/desk/fader');
    b.set('/desk/fader', 2);
    expect(await until(() => b.getLastError()?.code === 401)).toBe(true);

    a.set('/desk/fader', 3, { unlock: true });
    await a.get('/desk/fader');
    const seen: unknown[] = [];
    a.on('/desk/fader', (value) => seen.push(value));
    b.set('/desk/fader', 4);
    expect(await until(() => seen.includes(4))).toBe(true);
    expect(seen).not.toContain(2);
  });

  it('refuses a write at an old revision', async () => {
    a.set('/desk/scene', 'one');
    a.set('/desk/scene', 'two');
    await a.get('/desk/scene');
    b.clearError();
    b.set('/desk/scene', 'late', { revision: 1 });
    expect(await until(() => b.getLastError()?.code === 400)).toBe(true);
  });
});

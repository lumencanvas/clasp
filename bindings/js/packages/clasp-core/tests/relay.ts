// Helpers for tests that run against the relay binary, when it has been
// built (cargo build in deploy/relay). Set CLASP_RELAY_BIN to use another one.

import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdtempSync } from 'node:fs';
import { createServer, connect as tcpConnect } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const RELAY_BIN =
  process.env.CLASP_RELAY_BIN ??
  resolve(__dirname, '../../../../../deploy/relay/target/debug/clasp-relay');

export const RELAY_BUILT = existsSync(RELAY_BIN);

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

/** Whether `check` turns true within `ms`. */
export async function until(check: () => boolean, ms = 10_000): Promise<boolean> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (check()) return true;
    await new Promise((r) => setTimeout(r, 20));
  }
  return false;
}

/** Start a relay on `onPort` (a free port if omitted) with `args`, and wait until it listens. */
export async function spawnRelay(args: string[] = [], onPort?: number): Promise<{ relay: ChildProcess; url: string }> {
  const port = onPort ?? (await freePort());
  const relay = spawn(
    RELAY_BIN,
    ['--host', '127.0.0.1', '--ws-port', String(port), ...args],
    // An empty directory, so the relay finds no app config.
    { cwd: mkdtempSync(join(tmpdir(), 'clasp-test-')), stdio: 'ignore' },
  );
  if (!(await portOpen(port))) {
    relay.kill();
    throw new Error('the relay did not start');
  }
  return { relay, url: `ws://127.0.0.1:${port}` };
}

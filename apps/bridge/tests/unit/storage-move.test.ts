import { describe, it, expect, afterAll } from 'vitest';
import fs from 'fs';
import os from 'os';
import path from 'path';
import vm from 'vm';
import zlib from 'zlib';
import { moveFileStorage, MARKER } from '../../electron/storage-move.js';

const FIXTURES = path.join(__dirname, '..', 'fixtures', 'local-storage', 'log-only');
const dirs: string[] = [];

/** A profile whose file:// localStorage is the log-only fixture. */
function profile(withOldStorage = true): string {
  const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'bridge-profile-'));
  dirs.push(userData);
  if (withOldStorage) {
    const leveldb = path.join(userData, 'Local Storage', 'leveldb');
    fs.mkdirSync(leveldb, { recursive: true });
    const log = zlib.gunzipSync(fs.readFileSync(path.join(FIXTURES, '000003.log.gz')));
    fs.writeFileSync(path.join(leveldb, '000003.log'), log);
  }
  return userData;
}

afterAll(() => {
  for (const dir of dirs) fs.rmSync(dir, { recursive: true, force: true });
});

/** A BrowserWindow stand-in whose page runs scripts against `storage`. */
function fakeWindows(storage: Map<string, string>) {
  const loaded: string[] = [];
  let destroyed = 0;
  class FakeWindow {
    webContents = {
      executeJavaScript: async (script: string) =>
        vm.runInNewContext(script, {
          localStorage: {
            getItem: (k: string) => (storage.has(k) ? storage.get(k) : null),
            setItem: (k: string, v: string) => storage.set(k, String(v)),
          },
        }),
      session: { flushStorageData: () => {} },
    };
    async loadURL(url: string) {
      loaded.push(url);
    }
    destroy() {
      destroyed++;
    }
  }
  return { FakeWindow, loaded, destroyed: () => destroyed };
}

describe('moveFileStorage', () => {
  it('copies the app entries once and keeps values already on the new origin', async () => {
    const userData = profile();
    const storage = new Map([['clasp-bridge-rules', 'new']]);
    const { FakeWindow, loaded, destroyed } = fakeWindows(storage);
    const args = { BrowserWindow: FakeWindow, userData, blankUrl: 'app://bridge/__blank' };

    expect(await moveFileStorage(args)).toBe(3);
    expect(loaded).toEqual(['app://bridge/__blank']);
    expect(destroyed()).toBe(1);
    expect(storage.get('clasp-bridge-rules')).toBe('new');
    expect(storage.get('clasp-bridge-big')).toBe('abcdefgh'.repeat(12000));
    expect(storage.has('unrelated')).toBe(false);
    expect(fs.existsSync(path.join(userData, MARKER))).toBe(true);

    expect(await moveFileStorage(args)).toBe(0);
    expect(loaded.length).toBe(1);
  });

  it('opens no window when there is nothing to move', async () => {
    const userData = profile(false);
    const { FakeWindow, loaded } = fakeWindows(new Map());
    const args = { BrowserWindow: FakeWindow, userData, blankUrl: 'app://bridge/__blank' };
    expect(await moveFileStorage(args)).toBe(0);
    expect(loaded).toEqual([]);
    expect(fs.existsSync(path.join(userData, MARKER))).toBe(true);
  });
});

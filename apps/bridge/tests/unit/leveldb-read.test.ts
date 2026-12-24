import { describe, it, expect, afterAll } from 'vitest';
import fs from 'fs';
import os from 'os';
import path from 'path';
import zlib from 'zlib';
import { readLocalStorage, snappyDecompress } from '../../electron/leveldb-read.js';

// Real Chromium (Electron 43) localStorage, written by a file:// page as the
// 4.x app did, gzipped. log-only: one log file, with a 96 KB value whose
// record spans three blocks. table: a Snappy table from a flush, and a newer
// log that changes one key.
const FIXTURES = path.join(__dirname, '..', 'fixtures', 'local-storage');
const dirs: string[] = [];

function unpack(name: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'leveldb-'));
  dirs.push(dir);
  for (const file of fs.readdirSync(path.join(FIXTURES, name))) {
    const data = zlib.gunzipSync(fs.readFileSync(path.join(FIXTURES, name, file)));
    fs.writeFileSync(path.join(dir, file.replace(/\.gz$/, '')), data);
  }
  return dir;
}

afterAll(() => {
  for (const dir of dirs) fs.rmSync(dir, { recursive: true, force: true });
});

const SERVERS = JSON.stringify([{ id: 's1', name: 'Main' }]);
const NAMES = 'café łódź 東京';

describe('readLocalStorage', () => {
  it('reads a log, joining a record split across blocks', () => {
    expect(readLocalStorage(unpack('log-only'), 'file://')).toEqual({
      'clasp-bridge-servers': SERVERS,
      'clasp-bridge-rules': 'second',
      'clasp-bridge-names': NAMES,
      'clasp-bridge-big': 'abcdefgh'.repeat(12000),
      unrelated: 'u',
    });
  });

  it('reads a Snappy table, and a newer log entry wins', () => {
    const got = readLocalStorage(unpack('table'), 'file://');
    expect(got['clasp-bridge-rules']).toBe('fourth');
    expect(got['clasp-bridge-servers']).toBe(SERVERS);
    expect(got['clasp-bridge-names']).toBe(NAMES);
    for (let i = 0; i < 5; i++) {
      expect(got[`clasp-bridge-bulk${i}`]).toBe(String(i).repeat(10) + 'xyz'.repeat(400000) + i);
    }
    expect(got).not.toHaveProperty('clasp-bridge-bulk5');
    expect(got).not.toHaveProperty('clasp-bridge-gone');
  });

  it('reads nothing for another origin or a missing directory', () => {
    expect(readLocalStorage(unpack('log-only'), 'app://bridge')).toEqual({});
    expect(readLocalStorage(path.join(os.tmpdir(), 'no-such-leveldb-dir'), 'file://')).toEqual({});
  });

  it('uses the files it can read when one is damaged', () => {
    const dir = unpack('table');
    const table = path.join(dir, '000003.ldb');
    fs.writeFileSync(table, fs.readFileSync(table).subarray(0, 1000));
    expect(readLocalStorage(dir, 'file://')).toEqual({ 'clasp-bridge-rules': 'fourth' });
  });
});

describe('snappyDecompress', () => {
  it('expands literals and overlapping copies', () => {
    // "abc", then copy 6 bytes from 3 back, then "d".
    const input = Buffer.from([10, 0x08, 0x61, 0x62, 0x63, 0x09, 3, 0x00, 0x64]);
    expect(snappyDecompress(input).toString()).toBe('abcabcabcd');
  });

  it('refuses a copy from before the start', () => {
    expect(() => snappyDecompress(Buffer.from([4, 0x09, 3]))).toThrow();
  });
});

import { describe, it, expect } from 'vitest';
import { createFileGrants } from '../../electron/ipc/file-grants.js';

describe('file grants', () => {
  it('allows only the files the dialogs returned, each for its own use', () => {
    const g = createFileGrants();
    expect(g.canWrite('/Users/me/.zshrc')).toBe(false);
    expect(g.canRead('/Users/me/.ssh/id_ed25519')).toBe(false);

    g.grantWrite('/Users/me/Documents/clasp-config.json');
    g.grantRead(['/Users/me/Downloads/import.json']);
    expect(g.canWrite('/Users/me/Documents/clasp-config.json')).toBe(true);
    expect(g.canRead('/Users/me/Documents/clasp-config.json')).toBe(false);
    expect(g.canRead('/Users/me/Downloads/import.json')).toBe(true);
    expect(g.canWrite('/Users/me/Downloads/import.json')).toBe(false);
  });

  it('compares resolved paths, so dot segments do not escape a grant', () => {
    const g = createFileGrants();
    g.grantWrite('/Users/me/Documents/a.json');
    expect(g.canWrite('/Users/me/Documents/../Documents/a.json')).toBe(true);
    expect(g.canWrite('/Users/me/Documents/a.json/../../.zshrc')).toBe(false);
    expect(g.canWrite('')).toBe(false);
    expect(g.canWrite(undefined as unknown as string)).toBe(false);
  });
});

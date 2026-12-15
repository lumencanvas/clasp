import { describe, it, expect } from 'vitest';
import path from 'path';
import { resolveAppPath, serveApp, START_URL, BLANK_URL } from '../../electron/app-protocol.js';

const root = path.resolve('/app/dist');

describe('resolveAppPath', () => {
  it('serves files inside dist', () => {
    expect(resolveAppPath(root, START_URL)).toBe(path.join(root, 'index.html'));
    expect(resolveAppPath(root, 'app://bridge/')).toBe(path.join(root, 'index.html'));
    expect(resolveAppPath(root, 'app://bridge/assets/index-x.js?v=1#top')).toBe(
      path.join(root, 'assets', 'index-x.js')
    );
    expect(resolveAppPath(root, 'app://bridge/a%20b.css')).toBe(path.join(root, 'a b.css'));
  });

  it('never names a file outside dist', () => {
    for (const url of [
      'app://bridge/../package.json',
      'app://bridge/%2e%2e/package.json',
      'app://bridge/assets/%2e%2e%2f%2e%2e%2fsecret',
      'app://bridge/..%5c..%5csecret',
      'app://bridge/%2e%2e%2f%2e%2e%2f%2e%2e%2fetc/passwd',
    ]) {
      const file = resolveAppPath(root, url);
      if (file !== null) {
        const relative = path.relative(root, file);
        expect(relative.startsWith('..') || path.isAbsolute(relative), url).toBe(false);
      }
    }
  });

  it('refuses other hosts, other schemes and bad paths', () => {
    for (const url of [
      'app://other/index.html',
      'file:///etc/passwd',
      'app://bridge/a%00b',
      'app://bridge/%E0%A4%A',
      'not a url',
    ]) {
      expect(resolveAppPath(root, url), url).toBeNull();
    }
  });
});

describe('serveApp', () => {
  it('serves an empty page at BLANK_URL and nothing else outside dist', async () => {
    let handler: (request: { url: string }) => Promise<Response> | Response = () => {
      throw new Error('no handler');
    };
    const protocol = { handle: (_scheme: string, h: typeof handler) => (handler = h) };
    const fetched: string[] = [];
    const net = { fetch: async (url: string) => (fetched.push(url), new Response('file')) };
    serveApp(protocol, net, root);

    const blank = await handler({ url: BLANK_URL });
    expect(blank.status).toBe(200);
    expect(blank.headers.get('content-type')).toBe('text/html');
    expect(fetched).toEqual([]);

    expect((await handler({ url: 'app://other/index.html' })).status).toBe(404);
    await handler({ url: START_URL });
    expect(fetched).toEqual([`file://${path.join(root, 'index.html')}`]);
  });
});

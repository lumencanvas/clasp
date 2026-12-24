import { describe, it, expect, vi } from 'vitest';
import { isDocsUrl, isSameDocument, guardWebContents } from '../../electron/navigation.js';

function fakeContents(url: string) {
  const handlers: Record<string, (event: { preventDefault: () => void }, url?: string) => void> = {};
  let openHandler: (d: { url: string }) => { action: string } = () => ({ action: 'allow' });
  return {
    getURL: () => url,
    on: (name: string, fn: (typeof handlers)[string]) => {
      handlers[name] = fn;
    },
    setWindowOpenHandler: (fn: typeof openHandler) => {
      openHandler = fn;
    },
    navigate(target: string) {
      const event = { prevented: false, preventDefault() { this.prevented = true; } };
      handlers['will-navigate'](event, target);
      return event.prevented;
    },
    open: (target: string) => openHandler({ url: target }),
    attachWebview() {
      const event = { prevented: false, preventDefault() { this.prevented = true; } };
      handlers['will-attach-webview'](event);
      return event.prevented;
    },
  };
}

describe('navigation guard', () => {
  const app = 'file:///Applications/CLASP%20Bridge.app/dist/index.html#/';

  it('refuses navigation off the app page and opens only docs links outside', () => {
    const opened: string[] = [];
    const c = fakeContents(app);
    guardWebContents(c, (u: string) => opened.push(u));
    expect(c.navigate('https://evil.example/')).toBe(true);
    expect(c.navigate('file:///etc/passwd')).toBe(true);
    expect(c.navigate('https://docs.clasp.to/relay/cli')).toBe(true);
    expect(opened).toEqual(['https://docs.clasp.to/relay/cli']);
    // In-app hash routes are the same document.
    expect(c.navigate('file:///Applications/CLASP%20Bridge.app/dist/index.html#/logs')).toBe(false);
  });

  it('refuses every new window and webview', () => {
    const openExternal = vi.fn();
    const c = fakeContents(app);
    guardWebContents(c, openExternal);
    expect(c.open('https://evil.example/').action).toBe('deny');
    expect(c.open('https://docs.clasp.to/relay/auth').action).toBe('deny');
    expect(openExternal).toHaveBeenCalledTimes(1);
    expect(c.attachWebview()).toBe(true);
  });

  it('only https links to the CLASP site count as docs', () => {
    expect(isDocsUrl('https://clasp.to/')).toBe(true);
    expect(isDocsUrl('http://docs.clasp.to/')).toBe(false);
    expect(isDocsUrl('https://docs.clasp.to.evil.example/')).toBe(false);
    expect(isDocsUrl('javascript:alert(1)')).toBe(false);
    expect(isSameDocument('http://localhost:5173/#/a', 'http://localhost:5173/#/b')).toBe(true);
    expect(isSameDocument('http://localhost:5173/', 'http://localhost:5174/')).toBe(false);
  });
});

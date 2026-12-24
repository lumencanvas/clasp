import { describe, it, expect, vi, afterEach } from 'vitest';
import { createReplyTracker } from '../../electron/ipc/replies.js';

afterEach(() => {
  vi.useRealTimers();
});

describe('createReplyTracker', () => {
  it('resolves a create with the bridge info the service answers', async () => {
    const replies = createReplyTracker();
    const sent: string[] = [];
    const started = replies.wait('b1', () => sent.push('create b1'));
    expect(sent).toEqual(['create b1']);
    // Answers for other requests and other bridges do not settle it.
    expect(replies.handle({ type: 'ok', data: { deleted: 'b1' } })).toBe(false);
    expect(replies.handle({ type: 'ok', data: { id: 'b2' } })).toBe(false);
    expect(replies.handle({ type: 'ok', data: { id: 'b1', active: true } })).toBe(true);
    await expect(started).resolves.toEqual({ id: 'b1', active: true });
    expect(replies.size()).toBe(0);
  });

  it('rejects a create with the service error for that bridge', async () => {
    const replies = createReplyTracker();
    const started = replies.wait('dmx-1', () => {});
    // An error without a bridge id (another request's) is not this one's.
    expect(replies.handle({ type: 'error', message: 'Invalid JSON' })).toBe(false);
    expect(
      replies.handle({
        type: 'error',
        bridge_id: 'dmx-1',
        message: 'DMX port /dev/ttyUSB0 not found',
      })
    ).toBe(true);
    await expect(started).rejects.toThrow('DMX port /dev/ttyUSB0 not found');
  });

  it('assumes the bridge started when the service never answers for it', async () => {
    vi.useFakeTimers();
    const replies = createReplyTracker(1000);
    const started = replies.wait('old', () => {});
    vi.advanceTimersByTime(1000);
    await expect(started).resolves.toEqual({ id: 'old', assumed: true });
    expect(replies.size()).toBe(0);
  });

  it('fails what is pending when the service goes away', async () => {
    const replies = createReplyTracker();
    const started = replies.wait('b1', () => {});
    replies.failAll('The bridge service exited (code 1)');
    await expect(started).rejects.toThrow('exited');
  });

  it('rejects when the request cannot be sent', async () => {
    const replies = createReplyTracker();
    const started = replies.wait('b1', () => {
      throw new Error('stdin closed');
    });
    await expect(started).rejects.toThrow('stdin closed');
    expect(replies.size()).toBe(0);
  });
});

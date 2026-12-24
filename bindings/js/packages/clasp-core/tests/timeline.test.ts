import { describe, it, expect, afterAll } from 'vitest';
import type { ChildProcess } from 'node:child_process';
import { Clasp } from '../src/client';
import { decodeMessageBinary, encodeMessageBinary } from '../src/codec';
import { timelineFrom, timelineValue, type Timeline } from '../src/timeline';
import type { PublishMessage, Value } from '../src/types';
import { RELAY_BUILT, spawnRelay, until } from './relay';

const fade: Timeline = {
  keyframes: [
    { time: 0, value: 0, easing: 'linear' },
    { time: 1_000_000, value: 1, easing: 'ease-out' },
  ],
  loop: true,
};

const hex = (bytes: Uint8Array) => Buffer.from(bytes).toString('hex');

/**
 * The bytes of a Timeline PUBLISH of `fade` to /show/fade. The Rust and
 * Python codec tests decode these same bytes, so the three agree on the
 * timeline's wire form.
 */
export const FADE_PUBLISH_HEX =
  '2080000a2f73686f772f66616465010b000200096b65796672616d65730a00020b0003000474696d65070000000000000000000576616c75650700000000000000000006656173696e670800066c696e6561720b0003000474696d6507412e848000000000000576616c7565073ff00000000000000006656173696e67080008656173652d6f757400046c6f6f700101';

describe('Timeline values', () => {
  it('round-trip, with every optional field', () => {
    const full: Timeline = {
      keyframes: [
        { time: 0, value: [255, 0, 0], easing: 'step' },
        { time: 500_000, value: 0.5, easing: 'cubic-bezier', bezier: [0.25, 0.1, 0.25, 1] },
        { time: 2_000_000, value: 'end', easing: 'ease-in-out' },
      ],
      loop: false,
      startTime: 1_797_000_000_000_000,
      duration: 3_000_000,
    };
    expect(timelineFrom(timelineValue(full))).toEqual(full);
  });

  it('give an absent easing as linear', () => {
    const value = { keyframes: [{ time: 10, value: 1 }] };
    expect(timelineFrom(value)).toEqual({
      keyframes: [{ time: 10, value: 1, easing: 'linear' }],
      loop: false,
    });
  });

  it('are null for values that are not timelines', () => {
    const frame = (f: { [key: string]: Value }) => ({ keyframes: [f] });
    for (const value of [
      1,
      null,
      { value: 1 },
      frame({ value: 1 }),
      frame({ time: -1, value: 1 }),
      frame({ time: 0.5, value: 1 }),
      frame({ time: 0, value: 1, easing: 'bounce' }),
      frame({ time: 0, value: 1, bezier: [1] }),
      { keyframes: [], loop: 'yes' },
    ] as Value[]) {
      expect(timelineFrom(value), JSON.stringify(value)).toBeNull();
    }
  });

  it('cross the codec as the PUBLISH value, in the bytes the other codecs read', () => {
    const msg: PublishMessage = {
      type: 'PUBLISH',
      address: '/show/fade',
      signal: 'timeline',
      value: timelineValue(fade),
    };
    const bytes = encodeMessageBinary(msg);
    expect(hex(bytes)).toBe(FADE_PUBLISH_HEX);
    const back = decodeMessageBinary(bytes) as PublishMessage;
    expect(back.signal).toBe('timeline');
    expect(timelineFrom(back.value!)).toEqual(fade);
  });
});

describe.skipIf(!RELAY_BUILT)('Timelines through the relay', () => {
  let relay: ChildProcess | undefined;
  afterAll(() => relay?.kill());

  it('can be sent as one object, as 4.3 accepted without a throw', () => {
    const client = new Clasp('ws://unused', { reconnect: false });
    const sent: PublishMessage[] = [];
    (client as unknown as { send(m: PublishMessage): void }).send = (m) => sent.push(m);
    client.timeline('/show/fade', { ...fade, duration: 2_000_000, startTime: 5 });
    client.timeline('/show/empty', { loop: false } as Partial<Timeline>);
    client.timeline('/show/array', fade.keyframes, { loop: true, startTime: 5 });
    expect(timelineFrom(sent[0].value!)).toEqual({ ...fade, duration: 2_000_000, startTime: 5 });
    expect(sent[0].timestamp).toBe(5);
    expect(timelineFrom(sent[1].value!)).toEqual({ keyframes: [], loop: false });
    expect(sent[2].value).toEqual(timelineValue({ ...fade, startTime: 5 }));
  });

  it('reach a subscriber with their keyframes', async () => {
    const started = await spawnRelay();
    relay = started.relay;
    const listener = new Clasp(started.url, { reconnect: false });
    await listener.connect();
    const got: Value[] = [];
    listener.on('/show/**', (value) => got.push(value));
    await listener.get('/show/sync').catch(() => undefined);

    const sender = new Clasp(started.url, { reconnect: false });
    await sender.connect();
    const startTime = sender.time() + 1_000_000;
    sender.timeline('/show/fade', fade.keyframes, { loop: true, startTime });

    expect(await until(() => got.length > 0)).toBe(true);
    expect(timelineFrom(got[0])).toEqual({ ...fade, startTime });
    sender.close();
    listener.close();
  });
});

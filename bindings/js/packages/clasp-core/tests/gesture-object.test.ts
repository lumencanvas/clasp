import { describe, it, expect } from 'vitest';
import { Clasp } from '../src/client';
import type { PublishMessage } from '../src/types';

function capture() {
  const client = new Clasp('ws://unused');
  const sent: PublishMessage[] = [];
  (client as unknown as { send(m: PublishMessage): void }).send = (m) => sent.push(m);
  return { client, sent };
}

describe('gesture', () => {
  it('takes id, phase and payload as arguments', () => {
    const { client, sent } = capture();
    client.gesture('/touch/0', 7, 'move', { x: 1 });
    expect(sent[0]).toMatchObject({ signal: 'gesture', id: 7, phase: 'move', payload: { x: 1 } });
  });

  it('takes them as one object, as some 4.x apps call it', () => {
    const { client, sent } = capture();
    client.gesture('/touch/0', { id: 3, phase: 'start', x: 10, y: 20, pressure: 0.5 });
    client.gesture('/touch/0', { id: 3, phase: 'end' });
    expect(sent[0]).toMatchObject({
      signal: 'gesture',
      id: 3,
      phase: 'start',
      payload: { x: 10, y: 20, pressure: 0.5 },
    });
    expect(sent[1]).toMatchObject({ id: 3, phase: 'end', payload: null });
  });
});

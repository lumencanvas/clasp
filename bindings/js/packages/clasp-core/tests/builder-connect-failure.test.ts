import { describe, it, expect, afterAll } from 'vitest';
import { createServer, type Server, type Socket } from 'node:net';
import type { AddressInfo } from 'node:net';
import { createHash } from 'node:crypto';
import { ClaspBuilder } from '../src/builder';

// Complete the WebSocket handshake, then close before WELCOME, the way a
// relay that is shutting down does. (A refused handshake would not do: Node's
// WebSocket, unlike a browser's, fires no close event after one.)
function acceptThenClose(socket: Socket): void {
  socket.once('data', (data) => {
    const request = data.toString();
    const key = /sec-websocket-key: *(.+)\r\n/i.exec(request)?.[1] ?? '';
    const protocol = /sec-websocket-protocol: *([^,\r]+)/i.exec(request)?.[1];
    const accept = createHash('sha1')
      .update(key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11')
      .digest('base64');
    socket.write(
      'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n' +
        `Sec-WebSocket-Accept: ${accept}\r\n` +
        (protocol ? `Sec-WebSocket-Protocol: ${protocol}\r\n` : '') +
        '\r\n',
    );
    // A close frame, code 1001 (going away).
    socket.end(Buffer.from([0x88, 0x02, 0x03, 0xe9]));
  });
}

// A builder whose connect() fails never hands its client to the caller, so
// nothing could close it: it must not go on reconnecting in the background.
describe('ClaspBuilder.connect() that fails', () => {
  const servers: Server[] = [];
  afterAll(() => servers.forEach((s) => s.close()));

  it('leaves no client reconnecting', async () => {
    let connections = 0;
    const server = createServer((socket: Socket) => {
      connections++;
      acceptThenClose(socket);
    });
    servers.push(server);
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', () => r()));
    const { port } = server.address() as AddressInfo;

    const builder = new ClaspBuilder(`ws://127.0.0.1:${port}`).withReconnect(true, 20);
    await expect(builder.connect()).rejects.toThrow();
    await new Promise((r) => setTimeout(r, 400));

    expect(connections).toBe(1);
  });
});

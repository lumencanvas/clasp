const net = require('net');

/**
 * Resolve true once something accepts TCP connections at `host` and
 * `port`. False after `timeoutMs`, or as soon as `stopped()` is true.
 */
async function waitForPort(host, port, { timeoutMs = 10000, stopped = () => false } = {}) {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end && !stopped()) {
    const open = await new Promise((resolve) => {
      const socket = net.connect({ host, port });
      const done = (result) => { socket.destroy(); resolve(result); };
      socket.setTimeout(1000, () => done(false));
      socket.on('connect', () => done(true));
      socket.on('error', () => done(false));
    });
    if (open) return true;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  return false;
}

module.exports = { waitForPort };

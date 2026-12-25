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

/** True when something accepts TCP connections at `host` and `port` now. */
function answers(host, port) {
  return new Promise((resolve) => {
    const socket = net.connect({ host, port });
    const done = (result) => { socket.destroy(); resolve(result); };
    socket.setTimeout(500, () => done(false));
    socket.on('connect', () => done(true));
    socket.on('error', () => done(false));
  });
}

/**
 * True when another program listens at `host` and `port`: it still answers
 * after `settleMs`, time enough for a process just stopped to let go.
 */
async function portTaken(host, port, { settleMs = 1500 } = {}) {
  const end = Date.now() + settleMs;
  for (;;) {
    if (!(await answers(host, port))) return false;
    if (Date.now() >= end) return true;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

module.exports = { waitForPort, portTaken, answers };

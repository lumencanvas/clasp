// The Studio's other ports: its MQTT and OSC doors, sign-in, console and
// endpoints. The relay only logs a door it cannot open and runs on without
// it, so the app would show a Studio that is fine and a door that is not
// there. Each is checked before the start instead.

const dgram = require('dgram');
const { answers } = require('./wait-for-port');

const DOORS = [
  ['--mqtt-port', 'MQTT door', 'tcp'],
  ['--osc-port', 'OSC door', 'udp'],
  ['--quic-port', 'QUIC door', 'udp'],
  ['--auth-port', 'sign-in server', 'tcp'],
  ['--console-bind', 'console', 'tcp'],
  ['--health-port', 'health endpoint', 'tcp'],
  ['--metrics-port', 'metrics endpoint', 'tcp'],
];

/** The doors relay arguments open: `{ name, port, udp }`. */
function doorsOf(args) {
  const out = [];
  for (const [flag, name, kind] of DOORS) {
    const i = args.indexOf(flag);
    if (i < 0) continue;
    const port = Number(String(args[i + 1]).split(':').pop());
    if (Number.isInteger(port) && port > 0) out.push({ name, port, udp: kind === 'udp' });
  }
  return out;
}

/** Whether a UDP port on this computer is held by another program. */
function udpTaken(port) {
  return new Promise((resolve) => {
    const socket = dgram.createSocket({ type: 'udp4', reuseAddr: false });
    socket.once('error', (e) => {
      socket.close();
      resolve(e.code === 'EADDRINUSE');
    });
    socket.bind(port, '127.0.0.1', () => socket.close(() => resolve(false)));
  });
}

/** The first door another program holds, or null. */
async function takenDoor(args, { tcp = (port) => answers('127.0.0.1', port), udp = udpTaken } = {}) {
  for (const door of doorsOf(args)) {
    if (await (door.udp ? udp(door.port) : tcp(door.port))) return door;
  }
  return null;
}

module.exports = { doorsOf, takenDoor };

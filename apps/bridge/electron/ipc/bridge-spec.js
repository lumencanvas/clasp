// What the bridge service is asked to create for a connection. The CLI
// export (cli-export.js) prints the same spec as a `clasp bridge` command:
// the service and the CLI build bridges with the same code and options.

const {
  dmxBridgeConfig, mqttBridgeConfig, sacnBridgeSpec, artnetAddr, midiInput,
  withNamespace, socketIoBridgeConfig, webSocketAddr, socketIoUrl,
} = require('./protocols');
const { outputTarget } = require('./connection-io');
const { INDUSTRIAL, industrialSpec } = require('./industrial');

const RECEIVES = { target: 'clasp', target_addr: 'internal' };

function portOf(addr, fallback) {
  return parseInt(addr.split(':').pop(), 10) || fallback;
}

function httpOptions(config) {
  return {
    base_path: config.basePath || '/api',
    cors: config.cors !== false,
    cors_origins: String(config.corsOrigins || '').split(',').map((o) => o.trim()).filter(Boolean),
    ...(config.authToken ? { token: config.authToken } : {}),
  };
}

const specs = {
  osc(c) {
    const addr = `${c.bind || '0.0.0.0'}:${c.port || 9000}`;
    return { addr, ...outputTarget(c), options: {}, port: c.port || 9000, log: `OSC listening on ${addr}` };
  },
  mqtt(c) {
    const addr = `${c.host || 'localhost'}:${c.port || 1883}`;
    return { addr, options: mqttBridgeConfig(c), port: c.port || 1883, log: `MQTT connecting to ${addr}` };
  },
  websocket(c) {
    const addr = webSocketAddr(c);
    const mode = c.mode || 'server';
    return { addr, options: { mode }, port: portOf(addr, 8080), log: `WebSocket ${mode} on ${addr}` };
  },
  http(c) {
    const host = !c.host || c.host === 'localhost' ? '127.0.0.1' : c.host;
    const addr = c.bind || `${host}:${c.port || 3000}`;
    const options = httpOptions(c);
    return { addr, options, port: portOf(addr, 3000), log: `HTTP API on ${addr}${options.base_path}` };
  },
  artnet(c) {
    const addr = artnetAddr(c);
    const options = { subnet: c.subnet || 0, universe: c.universe || 0 };
    const log = `Art-Net on ${addr} (${options.subnet}:${options.universe})`;
    return { addr, ...outputTarget(c), options, port: portOf(addr, 6454), log };
  },
  sacn(c) {
    const { source_addr: addr, config: options } = sacnBridgeSpec(c);
    const log = `sACN universe ${options.universes.join(', ')} on ${addr}`;
    return { addr, options, port: c.port || 5568, log };
  },
  dmx(c) {
    const addr = c.serialPort || '/dev/ttyUSB0';
    return { addr, options: dmxBridgeConfig(c), port: null, log: `DMX on ${addr} (U${c.universe || 0})` };
  },
  midi(c) {
    const addr = midiInput(c);
    return { addr, ...outputTarget(c), options: {}, port: null, log: `MIDI ${addr}` };
  },
  socketio(c) {
    const addr = socketIoUrl(c);
    return { addr, options: socketIoBridgeConfig(c), port: portOf(addr, 3000), log: `Socket.IO connecting to ${addr}` };
  },
  ...Object.fromEntries(INDUSTRIAL.map((type) => [type, industrialSpec])),
};

/**
 * `{ request, port, log }` for a connection: the create_bridge fields, the
 * port to show for it, and its first log line. Throws when the form's
 * values cannot work.
 */
function bridgeSpec(config) {
  const type = config.type || config.protocol;
  if (!Object.hasOwn(specs, type)) throw new Error(`Unknown server type: ${type}`);
  const { addr, target, target_addr, options, port, log } = { ...RECEIVES, ...specs[type](config) };
  return {
    request: {
      source: type,
      source_addr: addr,
      target,
      target_addr,
      // The Socket.IO form's namespace is the Socket.IO one, already in options.
      config: type === 'socketio' ? options : withNamespace(options, config),
    },
    port,
    log,
  };
}

module.exports = { bridgeSpec };

// What a connection can do and where its signals live: the namespace it
// uses on the router, which way it carries signals, and where it sends.

const net = require('net');
const { isIndustrial, industrialProblem } = require('./industrial');

const DEFAULT_NAMESPACES = {
  osc: '/osc',
  midi: '/midi',
  artnet: '/artnet',
  sacn: '/sacn',
  dmx: '/dmx',
  mqtt: '/mqtt',
  websocket: '/ws',
  http: '/http',
  socketio: '/socketio',
  modbus: '/modbus',
  'modbus-rtu': '/modbus',
  opcua: '/opcua',
  s7: '/s7',
  melsec: '/melsec',
  fins: '/fins',
  knx: '/knx',
  iec104: '/iec104',
  iec61850: '/iec61850',
  'iec61850-goose': '/goose',
  can: '/can',
  j1939: '/j1939',
  canopen: '/canopen',
  mbus: '/mbus',
  logix: '/logix',
  ads: '/ads',
  bacnet: '/bacnet',
  sparkplug: '/sparkplug',
  zigbee2mqtt: '/zigbee',
  'zwave-js-ui': '/zwave',
  chirpstack: '/lorawan',
  ttn: '/ttn',
  mtconnect: '/mtconnect',
  'opcua-pubsub': '/pubsub',
};

function typeOf(config) {
  return config.type || config.protocol;
}

/**
 * The connection's namespace on the router, as the bridge service reads it:
 * a leading slash added, a trailing one dropped. The Socket.IO form's
 * namespace is the Socket.IO one, so that bridge keeps its default.
 */
function namespaceOf(config) {
  const type = typeOf(config);
  const fallback = DEFAULT_NAMESPACES[type] || `/${type}`;
  if (type === 'socketio') return fallback;
  const given = String(config.namespace || '').trim().replace(/\/+$/, '');
  if (!given) return fallback;
  return given.startsWith('/') ? given : `/${given}`;
}

/** True when `address` is below `namespace` (`/osc1/x` is not below `/osc`). */
function isUnder(namespace, address) {
  return typeof address === 'string' && address.startsWith(`${namespace}/`);
}

/** `address` below `namespace`, with the namespace put in front if missing. */
function underNamespace(namespace, address) {
  const path = address.startsWith('/') ? address : `/${address}`;
  return isUnder(namespace, path) ? path : `${namespace}${path}`;
}

/** Split `host:port`, `[v6]:port` or a bare host. */
function splitHostPort(text) {
  const v6 = text.match(/^\[([^\]]+)\](?::(\d+))?$/);
  if (v6) return { host: v6[1], port: v6[2] };
  if (net.isIPv6(text)) return { host: text };
  const i = text.lastIndexOf(':');
  return i < 0 ? { host: text } : { host: text.slice(0, i), port: text.slice(i + 1) };
}

/**
 * The `ip:port` the form's output address names, or null when it is empty.
 * The bridges send to an IP address and do not look names up, so a name is
 * refused here, where the form can show why, and not on every signal.
 */
function outputAddress(config, defaultPort) {
  const text = String(config.outputAddress || '').trim();
  if (!text) return null;
  const { host: given, port = defaultPort } = splitHostPort(text);
  const host = given === 'localhost' ? '127.0.0.1' : given;
  const portOk = /^\d+$/.test(String(port)) && Number(port) >= 1 && Number(port) <= 65535;
  if (!net.isIP(host) || !portOk) {
    throw new Error(
      `Output address "${text}" must be an IP address${defaultPort ? '' : ' and port'}, ` +
        `such as 192.168.1.20:${defaultPort || 8000}`
    );
  }
  return `${net.isIPv6(host) ? `[${host}]` : host}:${port}`;
}

/**
 * The create_bridge target. Naming the bridge's own protocol makes
 * `target_addr` its output; anything else leaves it receiving only.
 */
function outputTarget(config) {
  const type = typeOf(config);
  let out = null;
  if (type === 'osc') out = outputAddress(config);
  else if (type === 'artnet') out = outputAddress(config, 6454);
  else if (type === 'midi') out = config.outputPort || null;
  return out
    ? { target: type, target_addr: out }
    : { target: 'clasp', target_addr: 'internal' };
}

/**
 * Which way a connection carries signals: `input` from the protocol to the
 * router, `output` from the router to the protocol.
 */
function directionOf(config) {
  switch (typeOf(config)) {
    case 'osc':
    case 'artnet':
      return { input: true, output: Boolean(String(config.outputAddress || '').trim()) };
    case 'midi':
      return { input: true, output: Boolean(config.outputPort) };
    case 'sacn': {
      const mode = config.mode || 'receiver';
      return { input: mode !== 'sender', output: mode === 'sender' || mode === 'bidirectional' };
    }
    case 'dmx':
      return { input: false, output: true };
    default:
      // A PLC is read always, and written only with its writes on.
      if (isIndustrial(typeOf(config))) return { input: true, output: config.writes === true };
      return { input: true, output: true };
  }
}

/** Why a connection that only receives cannot send, for the user. */
function noOutputReason(config) {
  const name = config.name || typeOf(config);
  switch (typeOf(config)) {
    case 'osc':
    case 'artnet':
      return `"${name}" only receives: set its output address`;
    case 'midi':
      return `"${name}" only receives: pick an output port`;
    case 'sacn':
      return `"${name}" only receives: set its mode to Sender or Both`;
    default:
      if (isIndustrial(typeOf(config))) return `"${name}" only reads: turn its writes on`;
      return `"${name}" only receives`;
  }
}

/**
 * Why the bridge for `type` would ignore `address` (it answers "sent" even
 * then), or null when it can send to it.
 */
function addressProblem(config, address) {
  const type = typeOf(config);
  const namespace = namespaceOf(config);
  if (!isUnder(namespace, address)) return `${address} is not under ${namespace}`;
  if (isIndustrial(type)) return industrialProblem(config, namespace, address);
  const rest = address.slice(namespace.length + 1);
  if (['artnet', 'sacn', 'dmx'].includes(type)) {
    const parts = rest.match(/^(\d+)\/(\d+)$/);
    const channel = parts ? Number(parts[2]) : 0;
    if (!parts || channel < 1 || channel > 512) {
      return `${address} is not ${namespace}/<universe>/<channel 1 to 512>`;
    }
  }
  if (type === 'midi' && !/(^|\/)ch\/\d+\/(cc\/\d+|bend|program|note)$/.test(rest)) {
    return `${address} is not a MIDI address such as ${namespace}/default/ch/0/cc/7`;
  }
  return null;
}

module.exports = {
  DEFAULT_NAMESPACES,
  namespaceOf,
  isUnder,
  underNamespace,
  outputTarget,
  directionOf,
  noOutputReason,
  addressProblem,
};

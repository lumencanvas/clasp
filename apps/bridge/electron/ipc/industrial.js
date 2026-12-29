// Industrial devices: a PLC, a meter, an OPC UA server, OPC UA PubSub
// publishers, a substation's GOOSE, or a broker that Sparkplug B, Zigbee2MQTT, Z-Wave JS UI or a
// LoRaWAN server publishes to.
// The bridge service runs them as clasp-industrial gateways: each point a
// param under the device's namespace, read on a schedule, and written only
// when the connection's writes are on.

/** The industrial protocols, as the service names them. */
const INDUSTRIAL = [
  'modbus', 'modbus-rtu', 'opcua', 's7', 'melsec', 'fins', 'knx', 'iec104', 'iec61850', 'iec61850-goose', 'can', 'j1939', 'canopen', 'mbus', 'logix', 'ads', 'bacnet', 'sparkplug',
  'zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn', 'mtconnect', 'opcua-pubsub',
];

/**
 * The gateways that learn their points from what is on the broker: a
 * Sparkplug host from its edge nodes' births, the others from Zigbee2MQTT's
 * device list, Z-Wave JS UI's nodes, or the uplinks a LoRaWAN server passes
 * on, an MTConnect agent from its machines' device model, and an OPC UA
 * PubSub subscriber from what its publishers send. They take no point list,
 * and those on a broker no poll interval.
 */
const LEARNS = ['sparkplug', 'zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn', 'mtconnect', 'opcua-pubsub'];

/** The gateways that only read: a write is refused, so writes stay off. */
const READ_ONLY = ['mbus', 'mtconnect', 'opcua-pubsub', 'iec61850-goose'];

/** The gateways that ask on a schedule though they learn their points. */
const POLLS = ['mtconnect'];

/** The gateways the device sends to by itself: no poll interval. */
const PUSHES = ['knx', 'iec104', 'can', 'j1939', 'iec61850-goose'];

/** What the log calls each. */
const NAMES = {
  modbus: 'Modbus',
  'modbus-rtu': 'Modbus RTU',
  opcua: 'OPC UA',
  s7: 'S7',
  melsec: 'MELSEC',
  fins: 'Omron FINS',
  knx: 'KNX',
  iec104: 'IEC 104',
  iec61850: 'IEC 61850',
  'iec61850-goose': 'GOOSE',
  can: 'CAN',
  j1939: 'J1939',
  canopen: 'CANopen',
  mbus: 'M-Bus',
  logix: 'Logix',
  ads: 'ADS',
  bacnet: 'BACnet',
  sparkplug: 'Sparkplug B',
  zigbee2mqtt: 'Zigbee2MQTT',
  'zwave-js-ui': 'Z-Wave JS UI',
  chirpstack: 'ChirpStack',
  ttn: 'The Things Stack',
  mtconnect: 'MTConnect',
  'opcua-pubsub': 'OPC UA PubSub',
};

/** Whether `type` is an industrial protocol. */
function isIndustrial(type) {
  return INDUSTRIAL.includes(type);
}

/**
 * The device's address as the gateway reads it: `host` or `host:port` (the
 * protocol's port when left out), the endpoint URL for OPC UA, the serial
 * port for Modbus RTU.
 */
function deviceAddr(config) {
  const type = config.type || config.protocol;
  if (type === 'can' || type === 'j1939' || type === 'canopen') return canAddr(config);
  if (type === 'mbus') return mbusAddr(config);
  if (type === 'opcua-pubsub') return pubsubAddr(config);
  if (type === 'iec61850-goose') return gooseAddr(config);
  if (type === 'modbus-rtu') {
    const port = String(config.serialPort || '').trim();
    if (!port) throw new Error('Pick the serial port the device is on');
    return port;
  }
  const host = String(config.host || '').trim();
  if (!host) {
    if (type === 'opcua') throw new Error("Give the server's address, such as opc.tcp://10.0.0.7:4840");
    if (type === 'mtconnect') throw new Error("Give the agent's address, such as http://10.0.0.20:5000");
    if (type === 'knx' && config.device?.connection !== 'routing') throw new Error("Give the KNX IP interface's address, such as 10.0.0.40");
    if (type === 'iec104') throw new Error("Give the outstation's address, such as 10.0.0.30");
    if (type === 'iec61850') throw new Error("Give the IED's address, such as 10.0.0.31");
    // Routing needs no interface: the multicast group is on every network.
    if (type === 'knx' && config.device?.connection === 'routing') return '';
    throw new Error(LEARNS.includes(type) ? "Give the broker's address" : "Give the device's address");
  }
  if (type === 'mtconnect') {
    // A URL may name a device after the host: the port goes before it.
    const [, at, rest] = host.match(/^((?:https?:\/\/)?[^/]+)(.*)$/);
    return config.port && !/:\d+$/.test(at) ? `${at}:${config.port}${rest}` : host;
  }
  // Routing takes this computer's interface, with no port.
  if (type === 'knx' && config.device?.connection === 'routing') return host;
  if (config.port) return `${host}:${config.port}`;
  // MC protocol has no standard port: the PLC's Ethernet settings open one.
  if (type === 'melsec' && !/:\d+$/.test(host)) {
    throw new Error('Give the port the PLC opens for MC protocol (SLMP) in its Ethernet settings, such as 5000');
  }
  return host;
}

/**
 * A CAN bus's interface: an slcan adapter's serial port, a SocketCAN
 * interface, or an adapter behind a TCP serial server (`canVia`).
 */
function canAddr(config) {
  const via = config.canVia || 'serial';
  const host = String(config.host || '').trim();
  if (via === 'socketcan') {
    if (!host) throw new Error('Give the SocketCAN interface, such as can0');
    return `socketcan:${host}`;
  }
  if (via === 'tcp') {
    if (!host) throw new Error("Give the serial server's address");
    if (!config.port) throw new Error("Give the serial server's port");
    return `tcp://${host}:${config.port}`;
  }
  const port = String(config.serialPort || '').trim();
  if (!port) throw new Error("Pick the CAN adapter's serial port");
  return port;
}

/**
 * An M-Bus: a level converter's serial port, or an M-Bus gateway or serial
 * server on TCP (`mbusVia`).
 */
function mbusAddr(config) {
  if (config.mbusVia === 'tcp') {
    const host = String(config.host || '').trim().replace(/^tcp:\/\//, '');
    if (!host) throw new Error("Give the M-Bus gateway's address");
    if (/:\d+$/.test(host)) return `tcp://${host}`;
    if (!config.port) throw new Error("Give the M-Bus gateway's port, as its settings say");
    return `tcp://${host}:${config.port}`;
  }
  const port = String(config.serialPort || '').trim();
  if (!port) throw new Error("Pick the M-Bus level converter's serial port");
  return port;
}

/**
 * Where OPC UA PubSub is heard (`pubsubVia`): a UDP multicast group or this
 * computer's own address, 239.0.0.1 and port 4840 unless given, or an MQTT
 * broker, on 1883 unless given or its URL says mqtts://.
 */
function pubsubAddr(config) {
  const host = String(config.host || '').trim();
  if (config.pubsubVia === 'broker') {
    if (!host) throw new Error("Give the broker's address, such as 10.0.0.5 or mqtts://broker.local");
    const url = /^[a-z]+:\/\//i.test(host) ? host : `mqtt://${host}`;
    return config.port && !/:\d+$/.test(url.replace(/^[a-z]+:\/\//i, '')) ? `${url}:${config.port}` : url;
  }
  const at = host.replace(/^(opc\.udp|udp):\/\//i, '') || '239.0.0.1';
  return `opc.udp://${/:\d+$/.test(at) ? at : `${at}:${config.port || 4840}`}`;
}

/**
 * The network interface GOOSE is heard on, or none when a capture file is
 * played in its place.
 */
function gooseAddr(config) {
  const iface = String(config.host || '').trim();
  const capture = String(config.device?.capture || '').trim();
  if (!iface && !capture) throw new Error('Give the network interface the station bus is on, such as eth0, or a capture file to play');
  return capture ? '' : iface;
}

/**
 * The gateway's options from the app's form: the protocol's own settings
 * (`device`, by the gateway's names), the points, writes and the poll
 * interval. A gateway that learns its points (LEARNS) takes neither.
 */
function industrialOptions(config) {
  const type = config.type || config.protocol;
  const options = { ...(config.device || {}) };
  // The namespace is the form's own field (protocols.js withNamespace).
  delete options.namespace;
  const learns = LEARNS.includes(type);
  if (!learns) options.points = Array.isArray(config.points) ? config.points : [];
  // M-Bus meters, MTConnect, PubSub and GOOSE are only read: the gateway
  // refuses a writable point, or writes on.
  options.writes = config.writes === true && !READ_ONLY.includes(type);
  if (Number(config.intervalMs) > 0 && !PUSHES.includes(type) && (!learns || POLLS.includes(type))) options.interval_ms = Number(config.intervalMs);
  return options;
}

/**
 * Whether a bridge of `config` is given the values the router held from
 * before (the snapshot a subscription gets). Equipment that keeps its own
 * state, such as a PLC, is not: clasp_bridge's `sends_held_values`.
 */
function sendsHeldValues(config) {
  return !isIndustrial(config.type || config.protocol);
}

/** The create_bridge fields of an industrial connection. */
function industrialSpec(config) {
  const type = config.type || config.protocol;
  const addr = deviceAddr(config);
  const options = industrialOptions(config);
  const n = options.points?.length;
  const count = options.points ? `, ${n} ${n === 1 ? 'point' : 'points'}` : '';
  return { addr, options, port: null, log: `${NAMES[type]} ${addr}${count}${options.writes ? ', writes on' : ''}` };
}

/** Where under the namespace a point lives: its address, else its name. */
function pointAddress(namespace, point) {
  // Trimmed at both ends, as the gateway trims it.
  const at = String(point.address || point.name || '').trim().replace(/^\/+|\/+$/g, '');
  return `${namespace}/${at}`;
}

/**
 * Why a value sent to `address` would not reach the device, or null when
 * it would: writes off, no point there, or a point that is only read.
 */
function industrialProblem(config, namespace, address) {
  const name = config.name || NAMES[config.type || config.protocol];
  if ((config.type || config.protocol) === 'mtconnect') return `"${name}" only reads: MTConnect takes no writes`;
  if ((config.type || config.protocol) === 'mbus') return `"${name}" only reads: M-Bus meters are read only here`;
  if ((config.type || config.protocol) === 'opcua-pubsub') return `"${name}" only reads: a PubSub publisher takes nothing from a subscriber`;
  if ((config.type || config.protocol) === 'iec61850-goose') return `"${name}" only reads: GOOSE is listened to here, never sent`;
  if (config.writes !== true) return `"${name}" only reads: turn its writes on to send to it`;
  // What it learned is not known here: the gateway refuses a write to a
  // point that is only read, and its _status says so.
  if (LEARNS.includes(config.type || config.protocol)) return null;
  const point = (config.points || []).find((p) => pointAddress(namespace, p) === address);
  if (!point) return `${address} is not a point of "${name}"`;
  const access = String(point.access || 'read').trim().toLowerCase();
  if (!['write', 'w', 'wo', 'writeonly', 'readwrite', 'rw', 'read-write', 'read_write'].includes(access)) {
    return `${address} is read only: make the point readwrite to send to it`;
  }
  return null;
}

module.exports = {
  INDUSTRIAL, LEARNS, isIndustrial, sendsHeldValues, industrialSpec, industrialProblem, pointAddress,
};

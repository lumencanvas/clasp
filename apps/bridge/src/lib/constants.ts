import type { Protocol, AnyProtocol, TransformType } from './types'

export const protocolNames: Record<AnyProtocol, string> = {
  osc: 'OSC',
  midi: 'MIDI',
  artnet: 'Art-Net',
  sacn: 'sACN',
  dmx: 'DMX',
  clasp: 'CLASP',
  mqtt: 'MQTT',
  websocket: 'WS',
  socketio: 'SIO',
  http: 'HTTP',
  modbus: 'Modbus',
  'modbus-rtu': 'Modbus RTU',
  opcua: 'OPC UA',
  s7: 'S7',
  melsec: 'MELSEC',
  fins: 'Omron FINS',
  knx: 'KNX',
  logix: 'Logix',
  ads: 'ADS',
  bacnet: 'BACnet',
  sparkplug: 'Sparkplug',
  zigbee2mqtt: 'Zigbee',
  'zwave-js-ui': 'Z-Wave',
  chirpstack: 'ChirpStack',
  ttn: 'TTN',
  mtconnect: 'MTConnect',
}

export const protocolHints: Record<Protocol, string> = {
  osc: 'OSC connection - OSC messages from controllers into CLASP, and out to an output address',
  midi: 'MIDI connection - connect to MIDI devices and translate to/from CLASP signals',
  mqtt: 'MQTT connection - connect to an MQTT broker with full auth and QoS support',
  websocket: 'WebSocket connection - accept JSON or MsgPack messages from web apps',
  socketio: 'Socket.IO connection - real-time bidirectional event-based communication',
  http: 'HTTP connection - expose signals as HTTP endpoints for webhooks and integrations',
  artnet: 'Art-Net connection - DMX512 over Ethernet from lighting consoles, and out to an output address',
  sacn: 'sACN/E1.31 connection - industry-standard streaming ACN for professional lighting',
  dmx: 'DMX connection - connect directly to DMX fixtures via USB adapter',
  modbus: 'Modbus TCP device - registers and coils read as points, written with writes on',
  'modbus-rtu': 'Modbus RTU device - a serial line, read as points, written with writes on',
  opcua: 'OPC UA server - nodes read as points, written with writes on',
  s7: 'Siemens S7 PLC - data blocks and memory read as points, written with writes on',
  melsec: 'Mitsubishi MELSEC PLC - devices read as points over MC protocol, written with writes on',
  fins: 'Omron PLC - memory read as points over FINS, written with writes on',
  knx: 'KNX bus - group addresses as points through an IP interface or router, written with writes on',
  logix: 'Allen-Bradley Logix controller - tags read as points, written with writes on',
  ads: 'Beckhoff TwinCAT PLC over ADS - symbols read as points, written with writes on',
  bacnet: 'BACnet/IP device - objects read as points, commanded at a priority with writes on',
  sparkplug: 'Sparkplug B host - edge node metrics from a broker, commands with writes on',
  zigbee2mqtt: 'Zigbee2MQTT - its devices and groups as points, set with writes on',
  'zwave-js-ui': 'Z-Wave JS UI - its nodes and values as points, written with writes on',
  chirpstack: 'ChirpStack - LoRaWAN uplinks as points, downlinks with writes on',
  ttn: 'The Things Stack - LoRaWAN uplinks as points, downlinks with writes on',
  mtconnect: 'MTConnect agent - every machine tool data item learned, read only',
}

// Protocol badge CSS class mapping (matches global.css .device-protocol-badge.X)
export const protocolBadgeClass: Record<AnyProtocol, string> = {
  osc: 'osc',
  midi: 'midi',
  artnet: 'artnet',
  sacn: 'sacn',
  dmx: 'dmx',
  clasp: 'clasp',
  mqtt: 'mqtt',
  websocket: 'websocket',
  socketio: 'socketio',
  http: 'http',
  modbus: 'industrial',
  'modbus-rtu': 'industrial',
  opcua: 'industrial',
  s7: 'industrial',
  melsec: 'industrial',
  fins: 'industrial',
  knx: 'industrial',
  logix: 'industrial',
  ads: 'industrial',
  bacnet: 'industrial',
  sparkplug: 'industrial',
  zigbee2mqtt: 'industrial',
  'zwave-js-ui': 'industrial',
  chirpstack: 'industrial',
  ttn: 'industrial',
  mtconnect: 'industrial',
}

// Protocols that are "source" types in flow diagram (left side)
export const sourceProtocols: Protocol[] = ['osc', 'midi', 'mqtt', 'websocket', 'http', 'socketio', 'modbus', 'modbus-rtu', 'opcua', 's7', 'melsec', 'fins', 'knx', 'logix', 'ads', 'bacnet', 'sparkplug', 'zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn', 'mtconnect']
// Protocols that are "target" types in flow diagram (right side)
export const targetProtocols: Protocol[] = ['artnet', 'dmx', 'sacn']

// All protocol types available for connections
export const allProtocols: Protocol[] = ['osc', 'midi', 'mqtt', 'websocket', 'socketio', 'http', 'artnet', 'sacn', 'dmx', 'modbus', 'modbus-rtu', 'opcua', 's7', 'melsec', 'fins', 'knx', 'logix', 'ads', 'bacnet', 'sparkplug', 'zigbee2mqtt', 'zwave-js-ui', 'chirpstack', 'ttn', 'mtconnect']

export const transformTypes: { value: TransformType; label: string }[] = [
  { value: 'direct', label: 'Direct (pass-through)' },
  { value: 'scale', label: 'Scale (range mapping)' },
  { value: 'invert', label: 'Invert (1 - value)' },
  { value: 'clamp', label: 'Clamp (min/max)' },
  { value: 'round', label: 'Round (nearest int)' },
  { value: 'threshold', label: 'Threshold (on/off)' },
  { value: 'gate', label: 'Gate (> 0 = 1)' },
  { value: 'trigger', label: 'Trigger (any = 1)' },
  { value: 'toggle', label: 'Toggle (> 0.5 = 1)' },
  { value: 'deadzone', label: 'Deadzone (center null)' },
  { value: 'smooth', label: 'Smooth (EMA filter)' },
  { value: 'quantize', label: 'Quantize (snap steps)' },
  { value: 'curve', label: 'Curve (easing)' },
  { value: 'modulo', label: 'Modulo (wrap)' },
  { value: 'negate', label: 'Negate (-value)' },
  { value: 'power', label: 'Power (x^n)' },
  { value: 'expression', label: 'Expression (math)' },
  { value: 'javascript', label: 'JavaScript (custom)' },
  { value: 'wasm', label: 'WASM (LensVM module)' },
]

export const curveTypes = [
  { value: 'linear', label: 'Linear' },
  { value: 'ease-in', label: 'Ease In' },
  { value: 'ease-out', label: 'Ease Out' },
  { value: 'ease-in-out', label: 'Ease In/Out' },
  { value: 'exponential', label: 'Exponential' },
  { value: 'logarithmic', label: 'Logarithmic' },
]

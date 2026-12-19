/**
 * CLASP Bridge Workflow Presets
 *
 * Pre-configured setups for common creative workflows. Each preset is a
 * router, one connection per port, and the signal routes between them.
 *
 * Connections do not talk to each other: each one puts what it receives on
 * the router under its namespace, and sends out what is set there. A route
 * copies a signal from one to the other. Two connections of one protocol
 * need a namespace each.
 *
 * Outputs go to 127.0.0.1 (this computer) until the user edits the
 * connection; nothing is broadcast, and only OSC listens to the network.
 */

const router = { type: 'clasp', name: 'CLASP Router', address: 'localhost:7330', announce: false };

/** OSC from a phone or tablet, which is another machine: all interfaces. */
const oscInput = (port) => ({
  type: 'osc',
  name: 'OSC Input (TouchOSC/Lemur)',
  bind: '0.0.0.0',
  port,
});

const route = (source, target, transform = { type: 'direct' }) => ({ source, target, transform });

export const presets = [
  {
    id: 'latch-flow',
    name: 'Latch Flow Designer',
    description: 'OSC in on port 9000, passed on to Latch on this computer, port 8000',
    icon: 'latch',
    category: 'visual',
    tags: ['latch', 'osc', 'flow', 'visual', 'creative'],
    servers: [
      router,
      oscInput(9000),
      {
        type: 'osc',
        name: 'OSC Output (Latch)',
        bind: '127.0.0.1',
        port: 9001,
        outputAddress: '127.0.0.1:8000',
        namespace: '/latch',
      },
    ],
    bridges: [],
    mappings: [
      route({ protocol: 'osc', address: '/osc/**' }, { protocol: 'osc', address: '/latch/**' }),
    ],
  },

  {
    id: 'vj-setup',
    name: 'VJ Setup',
    description: 'TouchOSC/Lemur on port 9000, passed on to Resolume on this computer, port 7000',
    icon: 'video',
    category: 'visual',
    tags: ['vj', 'resolume', 'vdmx', 'touchosc', 'osc'],
    servers: [
      router,
      oscInput(9000),
      {
        type: 'osc',
        name: 'OSC Output (Resolume)',
        bind: '127.0.0.1',
        port: 9001,
        outputAddress: '127.0.0.1:7000',
        namespace: '/resolume',
      },
    ],
    bridges: [],
    mappings: [
      route({ protocol: 'osc', address: '/osc/**' }, { protocol: 'osc', address: '/resolume/**' }),
    ],
  },

  {
    id: 'lighting-console',
    name: 'Lighting Console',
    description: 'TouchOSC faders 1 to 4 to Art-Net channels 1 to 4, sent to this computer',
    icon: 'lightbulb',
    category: 'lighting',
    tags: ['lighting', 'artnet', 'osc', 'touchosc'],
    servers: [
      router,
      oscInput(8000),
      {
        type: 'artnet',
        name: 'Art-Net Output',
        // Not the Art-Net port, which the program receiving on this
        // computer needs for itself.
        host: '127.0.0.1',
        port: 6455,
        outputAddress: '127.0.0.1:6454',
        subnet: 0,
        universe: 0,
      },
    ],
    bridges: [],
    mappings: [1, 2, 3, 4].map((n) =>
      route(
        { protocol: 'osc', address: `/osc/1/fader${n}` },
        { protocol: 'artnet', address: `/artnet/0/${n}` },
        { type: 'scale', scaleInMin: 0, scaleInMax: 1, scaleOutMin: 0, scaleOutMax: 255 }
      )
    ),
  },

  {
    id: 'midi-hub',
    name: 'MIDI Hub',
    description: 'The first MIDI input, passed on to web pages on this computer over WebSocket',
    icon: 'music',
    category: 'audio',
    tags: ['midi', 'websocket', 'ableton', 'max'],
    servers: [
      router,
      { type: 'midi', name: 'MIDI Input', inputPort: 'default' },
      { type: 'websocket', name: 'WebSocket Server', host: '127.0.0.1', port: 8080, mode: 'server' },
    ],
    bridges: [],
    mappings: [
      route({ protocol: 'midi', address: '/midi/**' }, { protocol: 'websocket', address: '/ws/midi/**' }),
    ],
  },

  {
    id: 'sensor-network',
    name: 'Sensor Network',
    description: 'MQTT sensors and devices from a broker on this computer into CLASP',
    icon: 'cpu',
    category: 'iot',
    tags: ['mqtt', 'iot', 'sensors', 'arduino', 'esp32'],
    servers: [
      router,
      {
        type: 'mqtt',
        name: 'MQTT Broker Connection',
        host: 'localhost',
        port: 1883,
        topics: ['sensors/#', 'devices/#'],
      },
    ],
    bridges: [],
    mappings: [],
  },

  {
    id: 'web-control',
    name: 'Web Control',
    description: 'WebSocket (port 8080) and HTTP API (port 3000) for programs on this computer',
    icon: 'globe',
    category: 'web',
    tags: ['websocket', 'http', 'api', 'web', 'json'],
    servers: [
      router,
      { type: 'websocket', name: 'WebSocket Server', host: '127.0.0.1', port: 8080, mode: 'server' },
      // Listening beyond this computer needs a token (5.0).
      { type: 'http', name: 'HTTP REST API', host: '127.0.0.1', port: 3000, basePath: '/api' },
    ],
    bridges: [],
    mappings: [],
  },

  {
    id: 'minimal',
    name: 'Minimal Setup',
    description: 'Just a CLASP router on this computer',
    icon: 'zap',
    category: 'basic',
    tags: ['minimal', 'basic', 'simple'],
    servers: [router],
    bridges: [],
    mappings: [],
  },
];

// Category metadata for UI grouping
export const categories = {
  visual: { name: 'Visual/VJ', color: '#8b5cf6' },
  lighting: { name: 'Lighting', color: '#f59e0b' },
  audio: { name: 'Audio/MIDI', color: '#ec4899' },
  iot: { name: 'IoT/Sensors', color: '#22c55e' },
  web: { name: 'Web/API', color: '#3b82f6' },
  basic: { name: 'Basic', color: '#78716c' },
};

// Latch logo SVG for the preset icon
export const latchLogoSvg = `<svg viewBox="0 0 200 200" fill="none" xmlns="http://www.w3.org/2000/svg">
  <path d="M 50 35 L 25 35 Q 15 35 15 45 L 15 155 Q 15 165 25 165 L 50 165" fill="none" stroke="currentColor" stroke-width="12" stroke-linecap="round"/>
  <path d="M 150 35 L 175 35 Q 185 35 185 45 L 185 155 Q 185 165 175 165 L 150 165" fill="none" stroke="currentColor" stroke-width="12" stroke-linecap="round"/>
  <line x1="50" y1="75" x2="150" y2="75" stroke="currentColor" stroke-width="4"/>
  <line x1="50" y1="125" x2="150" y2="125" stroke="currentColor" stroke-width="4"/>
  <line x1="65" y1="115" x2="135" y2="85" stroke="currentColor" stroke-width="8" stroke-linecap="round"/>
  <rect x="58" y="108" width="18" height="14" rx="3" fill="#e85d3b"/>
  <rect x="130" y="80" width="14" height="10" rx="2" fill="#e85d3b"/>
</svg>`;

// Get preset by ID
export function getPreset(id) {
  return presets.find(p => p.id === id);
}

// Search presets by tag or name
export function searchPresets(query) {
  const q = query.toLowerCase();
  return presets.filter(p =>
    p.name.toLowerCase().includes(q) ||
    p.description.toLowerCase().includes(q) ||
    p.tags.some(t => t.includes(q))
  );
}

// Get presets by category
export function getPresetsByCategory(category) {
  return presets.filter(p => p.category === category);
}

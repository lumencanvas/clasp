import { describe, it, expect } from 'vitest';
import {
  assertProtocolBuilt,
  dmxBridgeConfig,
  mqttBridgeConfig,
  sacnBridgeSpec,
  artnetAddr,
  midiInput,
  withNamespace,
  socketIoBridgeConfig,
} from '../../electron/ipc/protocols.js';

describe('assertProtocolBuilt', () => {
  it('refuses a protocol the bridge service was built without', () => {
    expect(() => assertProtocolBuilt('sacn', ['osc', 'artnet'])).toThrow(
      /does not include sacn.*osc, artnet/
    );
  });

  it('allows a protocol the service has, and clasp always', () => {
    expect(() => assertProtocolBuilt('dmx', ['dmx'])).not.toThrow();
    expect(() => assertProtocolBuilt('clasp', [])).not.toThrow();
  });

  it('refuses nothing when the service did not list its protocols', () => {
    expect(() => assertProtocolBuilt('sacn', null)).not.toThrow();
  });
});

describe('dmxBridgeConfig', () => {
  it('passes the interface and refresh rate to the service', () => {
    expect(
      dmxBridgeConfig({ universe: 2, dmxInterface: 'open-dmx', refreshRate: 30 })
    ).toEqual({ universe: 2, interface: 'open-dmx', refresh_rate: 30 });
  });

  it('keeps a connection saved without an interface virtual, at 40 Hz', () => {
    // Saved before the interface could be chosen: it ran virtual then.
    expect(dmxBridgeConfig({ universe: 1, serialPort: '/dev/ttyUSB0' })).toEqual({
      universe: 1, interface: 'virtual', refresh_rate: 40,
    });
    expect(dmxBridgeConfig({})).toEqual({ universe: 0, interface: 'virtual', refresh_rate: 40 });
  });
});

describe('mqttBridgeConfig', () => {
  it('sends the credentials only when authentication is on', () => {
    const form = { username: 'u', password: 'p', topics: ['a/#'], qos: 1, keepAlive: 30, clientId: 'c1' };
    expect(mqttBridgeConfig({ ...form, authEnabled: true })).toEqual({
      topics: ['a/#'], qos: 1, keep_alive: 30, client_id: 'c1', username: 'u', password: 'p',
    });
    const off = mqttBridgeConfig({ ...form, authEnabled: false });
    expect(off.username).toBeUndefined();
    expect(off.password).toBeUndefined();
  });

  it('defaults to every topic', () => {
    expect(mqttBridgeConfig({})).toEqual({ topics: ['#'], qos: 0, keep_alive: 60 });
    expect(mqttBridgeConfig({ topics: [] }).topics).toEqual(['#']);
  });
});

describe('sacnBridgeSpec', () => {
  it('sends the universes, priority, name and address the form holds', () => {
    expect(
      sacnBridgeSpec({
        universes: [5, 6],
        priority: 150,
        sourceName: 'Desk',
        multicast: false,
        unicastDestinations: ['10.0.0.9'],
        host: '10.0.0.2',
        port: 5568,
      })
    ).toEqual({
      source_addr: '10.0.0.2:5568',
      config: {
        universes: [5, 6],
        priority: 150,
        multicast: false,
        source_name: 'Desk',
        unicast_destinations: ['10.0.0.9'],
      },
    });
  });

  it('prefers the advanced bind address and brackets IPv6', () => {
    expect(sacnBridgeSpec({ host: '0.0.0.0', bindAddress: '::1' }).source_addr).toBe('[::1]:5568');
  });

  it('keeps a connection saved with one universe and bind as it ran', () => {
    expect(sacnBridgeSpec({ universe: 3, bind: '192.168.1.4' })).toEqual({
      source_addr: '192.168.1.4:5568',
      config: { universes: [3], priority: 100, multicast: true },
    });
    expect(sacnBridgeSpec({ universes: [] }).config.universes).toEqual([1]);
  });
});

describe('artnetAddr', () => {
  it('listens where the form says', () => {
    expect(artnetAddr({ host: '10.0.0.2', port: 6455 })).toBe('10.0.0.2:6455');
    expect(artnetAddr({})).toBe('0.0.0.0:6454');
  });

  it('takes port 0 as any free port, for an output that only sends', () => {
    expect(artnetAddr({ host: '0.0.0.0', port: 0 })).toBe('0.0.0.0:0');
  });

  it('keeps the bind of a connection saved before the form had host and port', () => {
    expect(artnetAddr({ bind: '2.0.0.1:6454', host: '0.0.0.0' })).toBe('2.0.0.1:6454');
  });
});

describe('midiInput', () => {
  it('opens the input port the form picked', () => {
    expect(midiInput({ inputPort: 'nanoKONTROL2' })).toBe('nanoKONTROL2');
    expect(midiInput({ device: 'Old Device' })).toBe('Old Device');
    expect(midiInput({ inputPort: '' })).toBe('default');
  });
});

describe('withNamespace', () => {
  it('adds the form namespace when there is one', () => {
    expect(withNamespace({ universe: 1 }, { namespace: ' lights ' })).toEqual({
      universe: 1,
      namespace: 'lights',
    });
    expect(withNamespace({ universe: 1 }, { namespace: '' })).toEqual({ universe: 1 });
    expect(withNamespace({}, {})).toEqual({});
  });

  it('takes / alone as the default namespace', () => {
    // The OSC form showed / as its value, so a saved / is common.
    expect(withNamespace({ port: 9000 }, { namespace: '/' })).toEqual({ port: 9000 });
    expect(withNamespace({}, { namespace: ' // ' })).toEqual({});
  });
});

describe('socketIoBridgeConfig', () => {
  it('sends the form namespace as the Socket.IO namespace', () => {
    expect(socketIoBridgeConfig({ namespace: '/chat' })).toEqual({ sio_namespace: '/chat' });
    expect(socketIoBridgeConfig({})).toEqual({});
  });
});

import { describe, it, expect } from 'vitest';
import { assertProtocolBuilt, dmxBridgeConfig, mqttBridgeConfig } from '../../electron/ipc/protocols.js';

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

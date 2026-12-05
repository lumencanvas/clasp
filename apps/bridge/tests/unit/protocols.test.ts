import { describe, it, expect } from 'vitest';
import { assertProtocolBuilt, dmxBridgeConfig } from '../../electron/ipc/protocols.js';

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

  it('defaults to an ENTTEC DMX USB Pro at 40 Hz', () => {
    expect(dmxBridgeConfig({})).toEqual({ universe: 0, interface: 'enttec-pro', refresh_rate: 40 });
  });
});

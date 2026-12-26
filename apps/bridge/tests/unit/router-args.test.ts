import { describe, it, expect } from 'vitest';
import { routerArgs, listenAddress } from '../../electron/ipc/router-args.js';

describe('router command line', () => {
  it('binds localhost to loopback and does not announce unless asked', () => {
    const args = routerArgs({ address: 'localhost:7330', name: 'Studio' });
    expect(args).toEqual(['--listen', '127.0.0.1:7330', '--name', 'Studio']);
    expect(routerArgs({ address: '0.0.0.0:7330', announce: true })).toContain('--announce');
    expect(routerArgs({})).toEqual(['--listen', '127.0.0.1:7330', '--name', 'CLASP Bridge Server']);
  });

  it('reads an IPv6 address with its brackets', () => {
    expect(listenAddress('[::1]:7331')).toEqual({ host: '::1', port: '7331' });
    expect(routerArgs({ address: '[::1]:7331' }).slice(0, 2)).toEqual(['--listen', '[::1]:7331']);
  });

  it('passes max sessions and tokens', () => {
    expect(routerArgs({ address: '127.0.0.1:9000', maxSessions: 500 })).toEqual([
      '--listen', '127.0.0.1:9000', '--name', 'CLASP Bridge Server', '--max-sessions', '500',
    ]);
    const withFile = routerArgs({ authEnabled: true, tokenFileContent: 'cpsk_x' }, '/tmp/t.txt');
    expect(withFile.slice(-4)).toEqual(['--auth-mode', 'authenticated', '--token-file', '/tmp/t.txt']);
    const withToken = routerArgs({ token: 'cpsk_y' });
    expect(withToken.slice(-4)).toEqual(['--auth-mode', 'authenticated', '--token', 'cpsk_y']);
  });

  it('refuses options the bundled router does not have, naming them', () => {
    expect(() => routerArgs({ healthEnabled: true, paramTtl: 60, signalTtl: 5 })).toThrow(
      /does not support: TTL settings, health endpoint\./
    );
    expect(() => routerArgs({ authEnabled: true, authPort: 7350 })).toThrow(/auth server port/);
    // Unset and false options are fine.
    expect(() => routerArgs({ healthEnabled: false, rulesPath: '', paramTtl: undefined })).not.toThrow();
  });

  it('splits host and port at the last colon', () => {
    expect(listenAddress('[::1]:7330')).toEqual({ host: '::1', port: '7330' });
    expect(listenAddress('localhost')).toEqual({ host: '127.0.0.1', port: '7330' });
  });
});

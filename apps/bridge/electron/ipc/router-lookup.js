// Which router a connection uses, and how to reach it. A connection uses
// the router it was given or none: another router may be someone else's
// show, so there is no falling back.

const { runningServers } = require('./state');

/** The WebSocket URL of a router. 0.0.0.0 is not an address to dial. */
function routerUrl(address) {
  const text = String(address || 'localhost:7330').trim();
  const url = /^wss?:\/\//.test(text) ? text : `ws://${text}`;
  return url.replace(/^(wss?:\/\/)0\.0\.0\.0(?=[:/]|$)/, '$1127.0.0.1');
}

/** The token to connect with: the router's own, or the first it accepts. */
function routerToken(config) {
  if (config.token) return config.token;
  if (config.isRemote || !config.authEnabled) return undefined;
  const line = String(config.tokenFileContent || '').split('\n')
    .map((l) => l.trim()).find((l) => l && !l.startsWith('#'));
  return line ? line.split(/\s+/)[0] : undefined;
}

/** `{ router: { id, url, token } }`, or `{ error }` saying why there is none. */
function findRouter(routerId) {
  if (!routerId) return { error: 'No router chosen: edit the connection and choose one' };
  const server = runningServers.get(routerId);
  if (!server || server.config?.type !== 'clasp') return { error: 'Its router is not running' };
  if (server.status !== 'running') {
    return { error: `Its router "${server.config.name || routerId}" is not available` };
  }
  return {
    router: { id: routerId, url: routerUrl(server.config.address), token: routerToken(server.config) },
  };
}

module.exports = { findRouter, routerUrl, routerToken };

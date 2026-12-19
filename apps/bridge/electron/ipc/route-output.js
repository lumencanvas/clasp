// A signal route's output: a SET on the router at the target address. The
// target connection is subscribed to its namespace there, so the router
// delivers it (router-delivery.js) and CLASP clients see it too.

const {
  runningServers, bridgeRouterConnections, claspMonitors,
} = require('./state');
const { MSG, encodeClaspFrame } = require('./clasp-protocol');
const {
  namespaceOf, isUnder, directionOf, noOutputReason,
} = require('./connection-io');

const OPEN = 1;

/** An open, welcomed socket to a router, or null. */
function socketTo(routerId) {
  for (const conn of bridgeRouterConnections.values()) {
    if (conn.routerId === routerId && conn.welcomed && conn.ws.readyState === OPEN) return conn.ws;
  }
  const monitor = claspMonitors.get(routerId);
  return monitor && monitor.welcomed && monitor.readyState === OPEN ? monitor : null;
}

/** The routers where a connection of `protocol` takes `address`. */
function routersFor(protocol, address) {
  const ids = new Set();
  let reason = `No running ${protocol} connection takes ${address}`;
  for (const [bridgeId, server] of runningServers) {
    if (server.config?.type !== protocol) continue;
    if (!isUnder(namespaceOf(server.config), address)) continue;
    if (!directionOf(server.config).output) {
      reason = noOutputReason(server.config);
      continue;
    }
    const conn = bridgeRouterConnections.get(bridgeId);
    if (conn?.welcomed) ids.add(conn.routerId);
    else reason = `"${server.config.name || protocol}" is not connected to its router`;
  }
  return { ids, reason };
}

/**
 * Send a route's output. `sourceId` is the connection or router the signal
 * came from; a CLASP target goes to that router. Answers
 * `{ success, error? }`.
 */
function routeSignal({ sourceId, protocol, address, value }) {
  let routers;
  if (protocol === 'clasp') {
    const id = bridgeRouterConnections.get(sourceId)?.routerId || sourceId;
    routers = { ids: new Set([id]) };
  } else {
    routers = routersFor(protocol, address);
    if (routers.ids.size === 0) return { success: false, error: routers.reason };
  }

  const frame = encodeClaspFrame({ type: MSG.SET, address, value: value ?? null });
  let sent = 0;
  for (const id of routers.ids) {
    const ws = socketTo(id);
    if (!ws) continue;
    // Not recorded as an echo: a route from a bridge to itself must go out.
    ws.send(frame);
    sent++;
  }
  return sent > 0 ? { success: true } : { success: false, error: 'Not connected to the router' };
}

module.exports = { routeSignal };

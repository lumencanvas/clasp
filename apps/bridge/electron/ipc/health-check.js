// Is a router or connection working? Only what can be seen from here is
// claimed: `portOpen` is null where no TCP listener is expected (UDP
// protocols, devices, and bridges that are clients of a server elsewhere).

const {
  runningServers, claspMonitors, bridgeRouterConnections, isBridgeReady,
} = require('./state');
const { listenAddress } = require('./router-args');
const { bridgeSpec } = require('./bridge-spec');
const { waitForPort } = require('./wait-for-port');

/** The TCP address `server` listens on from this machine, or null. */
function tcpListener(server) {
  const { config } = server;
  const type = config?.type;
  let addr = null;
  if (type === 'clasp' && !server.remote) addr = config.address || 'localhost:7330';
  else if (type === 'http') addr = bridgeSpec(config).request.source_addr;
  else if (type === 'websocket' && (config.mode || 'server') === 'server') {
    addr = bridgeSpec(config).request.source_addr;
  }
  if (!addr) return null;
  const { host, port } = listenAddress(addr);
  const bare = host.replace(/^\[|\]$/g, '');
  return { host: { '0.0.0.0': '127.0.0.1', '::': '::1' }[bare] || bare, port: Number(port) };
}

async function checkHealth(id) {
  const server = runningServers.get(id);
  if (!server) return { healthy: false, error: 'Server not found' };

  const listener = tcpListener(server);
  const isRouter = server.config?.type === 'clasp';
  const stats = server.stats || {};
  const checks = {
    processRunning: server.process
      ? server.process.exitCode === null
      : server.status === 'running' && (isRouter || isBridgeReady()),
    portOpen: listener
      ? await waitForPort(listener.host, listener.port, { timeoutMs: 1000 })
      : null,
    // A connection without its router carries nothing.
    routerConnected: isRouter
      ? Boolean(claspMonitors.get(id)?.welcomed)
      : Boolean(bridgeRouterConnections.get(id)?.welcomed),
    lastActivityRecent: Boolean(stats.lastActivity) && Date.now() - stats.lastActivity < 60000,
    noRecentErrors: !stats.lastError || Date.now() - stats.lastError > 60000,
  };
  return {
    healthy: checks.processRunning && checks.portOpen !== false && checks.routerConnected,
    checks,
    status: server.status,
    uptime: stats.startTime ? Date.now() - stats.startTime : 0,
  };
}

module.exports = { checkHealth };

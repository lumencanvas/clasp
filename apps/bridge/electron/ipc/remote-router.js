// A router on another machine. It is kept with the routers this app runs,
// so connections, routes and the monitor treat both alike; here its state
// follows the monitor's connection, which is retried while it is down.

const { runningServers, claspMonitors, getMainWindow } = require('./state');
const { routerUrl, routerToken } = require('./router-lookup');
const {
  createClaspMonitor, connectWaitingBridges, dropBridgesOf,
} = require('./router-connection');

const RETRY_MS = 5000;

function setStatus(server, status, error) {
  server.status = status;
  getMainWindow()?.webContents.send('server-status', { id: server.config.id, status, error });
}

const current = (server) => runningServers.get(server.config.id) === server;

/** Connect once; rejects with the reason, and tries again later by itself. */
async function connect(server, retryMs) {
  const { id, address } = server.config;
  const lost = (error) => {
    if (!current(server)) return;
    setStatus(server, 'error', error);
    server.retry = setTimeout(() => connect(server, retryMs).catch(() => {}), retryMs);
  };
  try {
    const ws = await createClaspMonitor(id, routerUrl(address), routerToken(server.config));
    if (!current(server)) {
      ws.close();
      return;
    }
    ws.on('close', () => lost('Lost the connection to the router'));
    setStatus(server, 'running');
    connectWaitingBridges(id);
  } catch (err) {
    // A refused token stays refused until the user changes it.
    if (err.refused) setStatus(server, 'error', err.message);
    else lost(err.message);
    throw err;
  }
}

async function startRemoteRouter(config, stats, { retryMs = RETRY_MS } = {}) {
  const url = new URL(routerUrl(config.address));
  const server = {
    process: null,
    remote: true,
    config,
    status: 'starting',
    logs: [],
    port: Number(url.port) || (url.protocol === 'wss:' ? 443 : 80),
    stats,
  };
  runningServers.set(config.id, server);
  await connect(server, retryMs);
  return { id: config.id, status: server.status };
}

function stopRemoteRouter(server) {
  clearTimeout(server.retry);
  runningServers.delete(server.config.id);
  claspMonitors.get(server.config.id)?.close();
  claspMonitors.delete(server.config.id);
  dropBridgesOf(server.config.id, 'Its router was removed');
}

module.exports = { startRemoteRouter, stopRemoteRouter };

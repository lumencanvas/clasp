const { spawn } = require('child_process');
const { app } = require('electron');
const path = require('path');
const fs = require('fs');
const {
  runningServers, claspMonitors, bridgeRouterConnections,
  MAX_LOG_LINES, getMainWindow, isBridgeReady, getBridgeProtocols,
} = require('./state');
const { sendToBridge, createBridgeOnService } = require('./bridge-service');
const {
  connectBridgeToRouter, connectWaitingBridges, dropBridgesOf, createClaspMonitor,
} = require('./router-connection');
const { startRemoteRouter, stopRemoteRouter } = require('./remote-router');
const { routerToken } = require('./router-lookup');
const { getBinaryPath } = require('./paths');
const { waitForPort } = require('./wait-for-port');
const { routerArgs, listenAddress } = require('./router-args');
const { assertProtocolBuilt } = require('./protocols');
const { bridgeSpec } = require('./bridge-spec');

function createServerStats() {
  return {
    startTime: Date.now(),
    messagesIn: 0,
    messagesOut: 0,
    bytesIn: 0,
    bytesOut: 0,
    errors: 0,
    connections: 0,
    lastActivity: null,
    lastError: null,
  };
}

async function startClaspServer(config) {
  const existing = runningServers.get(config.id);
  if (existing && existing.status !== 'stopped') {
    return existing.status === 'running';
  }

  const routerPath = getBinaryPath('clasp-router');
  const { host, port } = listenAddress(config.address);
  // Where this app reaches it: 0.0.0.0 is not an address to dial.
  const dialHost = host === '0.0.0.0' ? '127.0.0.1' : host;

  // Auth: the token file is written only when the options are all supported.
  let tokenFilePath = null;
  if (config.authEnabled && config.tokenFileContent) {
    tokenFilePath = path.join(app.getPath('userData'), 'tokens', `tokens-${config.id}.txt`);
  }
  const args = routerArgs(config, tokenFilePath);
  if (tokenFilePath) {
    fs.mkdirSync(path.dirname(tokenFilePath), { recursive: true, mode: 0o700 });
    fs.writeFileSync(tokenFilePath, config.tokenFileContent, { encoding: 'utf8', mode: 0o600 });
  }

  return new Promise((resolve, reject) => {
    try {
      const proc = spawn(routerPath, args, {
        stdio: ['pipe', 'pipe', 'pipe'],
      });

      const serverState = {
        process: proc,
        config,
        status: 'starting',
        logs: [],
        port: parseInt(port),
        stats: createServerStats(),
        tokenFilePath,
      };

      const mainWindow = getMainWindow();

      const addLog = (message, type = 'info') => {
        serverState.logs.push({ timestamp: Date.now(), message, type });
        if (serverState.logs.length > MAX_LOG_LINES) {
          serverState.logs.shift();
        }
        const mw = getMainWindow();
        mw?.webContents.send('server-log', {
          serverId: config.id,
          log: { timestamp: Date.now(), message, type },
        });
      };

      proc.stdout.on('data', (data) => {
        const lines = data.toString().trim().split('\n');
        for (const line of lines) {
          addLog(line, 'stdout');
          if (line.includes('Listening on') || line.includes('Router ready') || line.includes('accepting connections')) {
            serverState.status = 'running';
            getMainWindow()?.webContents.send('server-status', {
              id: config.id,
              status: 'running',
            });
          }
        }
      });

      proc.stderr.on('data', (data) => {
        const lines = data.toString().trim().split('\n');
        for (const line of lines) {
          addLog(line, 'stderr');
          if (line.includes('Listening on') || line.includes('Router ready') || line.includes('accepting connections')) {
            serverState.status = 'running';
            getMainWindow()?.webContents.send('server-status', {
              id: config.id,
              status: 'running',
            });
          }
        }
      });

      proc.on('close', (code) => {
        addLog(`Process exited with code ${code}`, code === 0 ? 'info' : 'error');
        serverState.status = code === 0 ? 'stopped' : 'error';
        getMainWindow()?.webContents.send('server-status', {
          id: config.id,
          status: serverState.status,
          exitCode: code,
        });

        // Close all bridge connections using this router
        dropBridgesOf(config.id, 'Router stopped');

        runningServers.delete(config.id);
      });

      proc.on('error', (err) => {
        addLog(`Process error: ${err.message}`, 'error');
        serverState.status = 'error';
        serverState.error = err.message;
        getMainWindow()?.webContents.send('server-status', {
          id: config.id,
          status: 'error',
          error: err.message,
        });
        reject(new Error(err.message));
      });

      runningServers.set(config.id, serverState);

      // The first start of a new binary can take seconds (the system checks
      // it), and a bridge that finds no router does not try again.
      const exited = () => proc.exitCode !== null || proc.signalCode !== null;
      waitForPort(dialHost, parseInt(port), { stopped: exited }).then(async () => {
        if (exited()) {
          const last = serverState.logs.filter((l) => l.type !== 'info').pop();
          reject(new Error(`The router stopped while starting: ${last ? last.message : `exit code ${proc.exitCode}`}`));
          return;
        }
        if (serverState.status === 'starting') {
          // Fallback: assume running if stdout hasn't confirmed yet
          serverState.status = 'running';
          getMainWindow()?.webContents.send('server-status', {
            id: config.id,
            status: 'running',
          });
        }

        try {
          await createClaspMonitor(config.id, `ws://${dialHost}:${port}`, routerToken(config));
        } catch (err) {
          // Non-critical
        }

        connectWaitingBridges(config.id);
        resolve({ id: config.id, status: serverState.status });
      }).catch(reject);

    } catch (err) {
      reject(err);
    }
  });
}

function createBridgeServer(config, logMessage, port = null) {
  const serverState = {
    process: null,
    config: { ...config, target_addr: 'internal' },
    status: 'running',
    logs: [{ timestamp: Date.now(), message: logMessage, type: 'info' }],
    port,
    stats: createServerStats(),
  };

  runningServers.set(config.id, serverState);

  connectBridgeToRouter(config.id).catch(err => {
    console.error(`Failed to connect bridge ${config.id} to router:`, err);
  });

  return { id: config.id, status: 'running' };
}

async function startBridge(config) {
  const { request, port, log } = bridgeSpec(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');
  await createBridgeOnService({ type: 'create_bridge', id: config.id, ...request });
  return createBridgeServer(config, log, port);
}

async function startServer(config) {
  const serverType = config.type || config.protocol || 'clasp';
  const serverId = config.id || Date.now().toString();
  config.id = serverId;

  assertProtocolBuilt(serverType, getBridgeProtocols());

  // Saving an edited connection starts it again under its id; the running
  // one holds its port until it is stopped.
  const isLocalRouter = serverType === 'clasp' && !config.isRemote;
  if (!isLocalRouter && runningServers.has(serverId)) await stopServer(serverId);

  let result;
  if (isLocalRouter) result = await startClaspServer(config);
  else if (serverType === 'clasp') result = await startRemoteRouter(config, createServerStats());
  else result = await startBridge(config);
  return { id: serverId, status: result.status || 'running' };
}

async function stopServer(id) {
  const server = runningServers.get(id);
  if (!server) return false;
  if (server.remote) {
    stopRemoteRouter(server);
    return true;
  }

  if (claspMonitors.has(id)) {
    try {
      claspMonitors.get(id).close();
      claspMonitors.delete(id);
    } catch (e) { /* ignore */ }
  }

  if (server.process) {
    server.process.kill('SIGTERM');
    await new Promise(resolve => setTimeout(resolve, 500));
    if (server.process && server.process.exitCode === null) {
      server.process.kill('SIGKILL');
    }
    if (server.tokenFilePath) {
      try { fs.unlinkSync(server.tokenFilePath); } catch (e) { /* ignore */ }
    }
  } else {
    if (isBridgeReady()) {
      sendToBridge({ type: 'delete_bridge', id });
    }
    if (bridgeRouterConnections.has(id)) {
      try {
        const conn = bridgeRouterConnections.get(id);
        if (conn.ws) conn.ws.close();
      } catch (e) { /* ignore */ }
      bridgeRouterConnections.delete(id);
    }
    runningServers.delete(id);
  }

  return true;
}

async function stopAllServers() {
  const ids = Array.from(runningServers.keys());
  for (const id of ids) {
    await stopServer(id);
  }
}

module.exports = {
  createServerStats,
  startServer,
  stopServer,
  stopAllServers,
};

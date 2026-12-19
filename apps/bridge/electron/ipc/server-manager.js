const { spawn } = require('child_process');
const { app } = require('electron');
const path = require('path');
const fs = require('fs');
const {
  runningServers, claspMonitors, bridgeRouterConnections,
  MAX_LOG_LINES, getMainWindow, isBridgeReady, getBridgeProtocols,
} = require('./state');
const { sendToBridge, createBridgeOnService } = require('./bridge-service');
const { connectBridgeToRouter, createClaspMonitor } = require('./router-connection');
const { getBinaryPath } = require('./paths');
const { waitForPort } = require('./wait-for-port');
const { routerArgs, listenAddress } = require('./router-args');
const {
  assertProtocolBuilt,
  dmxBridgeConfig,
  mqttBridgeConfig,
  sacnBridgeSpec,
  artnetAddr,
  midiInput,
  withNamespace,
  socketIoBridgeConfig,
  webSocketAddr,
  socketIoUrl,
} = require('./protocols');
const { outputTarget } = require('./connection-io');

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
        for (const [bridgeId, conn] of bridgeRouterConnections) {
          if (conn.routerId === config.id) {
            try { conn.ws.close(); } catch (e) { /* ignore */ }
            bridgeRouterConnections.delete(bridgeId);
            getMainWindow()?.webContents.send('bridge-router-status', {
              bridgeId,
              connected: false,
              error: 'Router stopped',
            });
          }
        }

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
          await createClaspMonitor(config.id, `ws://${dialHost}:${port}`, config.token);
        } catch (err) {
          // Non-critical
        }

        // Connect any bridges waiting for a router
        for (const [bridgeId, server] of runningServers) {
          if (server.config?.target_addr === 'internal' && !bridgeRouterConnections.has(bridgeId)) {
            connectBridgeToRouter(bridgeId, server.config?.routerId).catch(err => {
              console.error(`Failed to connect bridge ${bridgeId} to new router:`, err);
            });
          }
        }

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

  connectBridgeToRouter(config.id, config.routerId).catch(err => {
    console.error(`Failed to connect bridge ${config.id} to router:`, err);
  });

  return { id: config.id, status: 'running' };
}

async function startOscServer(config) {
  const addr = `${config.bind || '0.0.0.0'}:${config.port || 9000}`;
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'osc',
    source_addr: addr,
    ...outputTarget(config),
    config: withNamespace({}, config),
  });

  return createBridgeServer(config, `OSC listening on ${addr}`, config.port || 9000);
}

async function startMqttServer(config) {
  const addr = `${config.host || 'localhost'}:${config.port || 1883}`;
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'mqtt',
    source_addr: addr,
    target: 'clasp',
    target_addr: 'internal',
    config: withNamespace(mqttBridgeConfig(config), config),
  });

  return createBridgeServer(config, `MQTT connecting to ${addr}`, config.port || 1883);
}

async function startWebSocketServer(config) {
  const addr = webSocketAddr(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'websocket',
    source_addr: addr,
    target: 'clasp',
    target_addr: 'internal',
    config: withNamespace({ mode: config.mode || 'server' }, config),
  });

  return createBridgeServer(
    config,
    `WebSocket ${config.mode || 'server'} on ${addr}`,
    parseInt(addr.split(':').pop()) || 8080
  );
}

async function startHttpServer(config) {
  // The form's host and port (it used to be ignored: always 0.0.0.0:3000).
  const host = !config.host || config.host === 'localhost' ? '127.0.0.1' : config.host;
  const addr = config.bind || `${host}:${config.port || 3000}`;
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'http',
    source_addr: addr,
    target: 'clasp',
    target_addr: 'internal',
    config: withNamespace({
      base_path: config.basePath || '/api',
      cors: config.cors !== false,
      cors_origins: String(config.corsOrigins || '')
        .split(',')
        .map((o) => o.trim())
        .filter(Boolean),
      ...(config.authToken ? { token: config.authToken } : {}),
    }, config),
  });

  return createBridgeServer(
    config,
    `HTTP API on ${addr}${config.basePath || '/api'}`,
    parseInt(addr.split(':')[1]) || 3000
  );
}

async function startArtNetServer(config) {
  const addr = artnetAddr(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'artnet',
    source_addr: addr,
    ...outputTarget(config),
    config: withNamespace({
      subnet: config.subnet || 0,
      universe: config.universe || 0,
    }, config),
  });

  return createBridgeServer(
    config,
    `Art-Net on ${addr} (${config.subnet || 0}:${config.universe || 0})`,
    parseInt(addr.split(':').pop()) || 6454
  );
}

async function startSacnServer(config) {
  const spec = sacnBridgeSpec(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'sacn',
    source_addr: spec.source_addr,
    target: 'clasp',
    target_addr: 'internal',
    config: withNamespace(spec.config, config),
  });

  const list = spec.config.universes.join(', ');
  return createBridgeServer(config, `sACN universe ${list} on ${spec.source_addr}`, config.port || 5568);
}

async function startDmxServer(config) {
  const serialPort = config.serialPort || '/dev/ttyUSB0';
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'dmx',
    source_addr: serialPort,
    target: 'clasp',
    target_addr: 'internal',
    config: withNamespace(dmxBridgeConfig(config), config),
  });

  return createBridgeServer(
    config,
    `DMX on ${serialPort} (U${config.universe || 0})`,
    null
  );
}

async function startMidiServer(config) {
  const input = midiInput(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'midi',
    source_addr: input,
    ...outputTarget(config),
    config: withNamespace({}, config),
  });

  return createBridgeServer(config, `MIDI ${input}`, null);
}

async function startSocketIoServer(config) {
  const addr = socketIoUrl(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');

  await createBridgeOnService({
    type: 'create_bridge',
    id: config.id,
    source: 'socketio',
    source_addr: addr,
    target: 'clasp',
    target_addr: 'internal',
    config: socketIoBridgeConfig(config),
  });

  return createBridgeServer(
    config,
    `Socket.IO connecting to ${addr}`,
    parseInt(addr.split(':').pop()) || 3000
  );
}

async function startServer(config) {
  const serverType = config.type || config.protocol || 'clasp';
  const serverId = config.id || Date.now().toString();
  config.id = serverId;

  const starters = {
    clasp: startClaspServer,
    osc: startOscServer,
    mqtt: startMqttServer,
    websocket: startWebSocketServer,
    http: startHttpServer,
    artnet: startArtNetServer,
    sacn: startSacnServer,
    dmx: startDmxServer,
    midi: startMidiServer,
    socketio: startSocketIoServer,
  };

  const starter = starters[serverType];
  if (!starter) throw new Error(`Unknown server type: ${serverType}`);
  assertProtocolBuilt(serverType, getBridgeProtocols());

  // Saving an edited connection starts it again under its id; the running
  // one holds its port until it is stopped.
  if (serverType !== 'clasp' && runningServers.has(serverId)) await stopServer(serverId);

  const result = await starter(config);
  return { id: serverId, status: result.status || 'running' };
}

async function stopServer(id) {
  const server = runningServers.get(id);
  if (!server) return false;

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

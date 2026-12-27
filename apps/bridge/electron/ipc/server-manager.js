const { spawn } = require('child_process');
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
const { waitForPort, portTaken } = require('./wait-for-port');
const { leftovers, stopLeftoversOnce } = require('./leftovers');
const { takenDoor } = require('./door-ports');
const { listenAddress } = require('./router-args');
const { studioCommand } = require('./studio-engine');
const { parseLogLine } = require('./log-line');
const { assertProtocolBuilt } = require('./protocols');
const { bridgeSpec } = require('./bridge-spec');
const { namespaceTaken } = require('./gateway-namespaces');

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

// Starts under way, by id: a second start of the same Studio while one is
// on its way (a double click, a restart during a start) waits for it
// instead of starting a second relay that would be left untracked.
const starting = new Map();

function startClaspServer(config) {
  const pending = starting.get(config.id);
  if (pending) return pending;
  const start = startClaspServerNow(config).finally(() => starting.delete(config.id));
  starting.set(config.id, start);
  return start;
}

async function startClaspServerNow(config) {
  const existing = runningServers.get(config.id);
  if (existing && existing.status !== 'stopped') {
    return existing.status === 'running';
  }

  const { host, port } = listenAddress(config.address);
  // Where this app reaches it: 0.0.0.0 is not an address to dial.
  const dialHost = host === '0.0.0.0' ? '127.0.0.1' : host;

  // A Studio a crash left running holds the port: stop it first, and give
  // it time to let go (it drains its sessions).
  const stoppedLeftovers = await stopLeftoversOnce();

  // Something else on the port would answer the wait below as if it were
  // the Studio, and the Studio could not listen there.
  if (await portTaken(dialHost, parseInt(port), { settleMs: stoppedLeftovers ? 5000 : 1500 })) {
    throw new Error(`Port ${port} is taken by another program. Pick another port in the Studio settings, or quit that program.`);
  }

  // The relay, or the router when the relay is not there (studio-engine.js).
  const { engine, command, args, authPort, cwd, tokenFilePath, notes = [] } = studioCommand(config);
  const door = engine === 'relay' ? await takenDoor(args) : null;
  if (door) {
    throw new Error(`Port ${door.port} for the Studio's ${door.name} is taken by another program. Pick another port for it in the Studio settings, or quit that program.`);
  }

  return new Promise((resolve, reject) => {
    try {
      const proc = spawn(command, args, {
        stdio: ['pipe', 'pipe', 'pipe'],
        ...(cwd ? { cwd } : {}),
      });
      // Kept in the profile until it exits (leftovers.js).
      leftovers().remember(proc.pid, command);

      const serverState = {
        process: proc,
        config,
        engine,
        authPort,
        status: 'starting',
        logs: [],
        port: parseInt(port),
        stats: createServerStats(),
        tokenFilePath,
      };

      const mainWindow = getMainWindow();

      const addLog = (raw, type = 'info') => {
        // Colour codes out, the level read from the line (log-line.js).
        const { level, message } = parseLogLine(raw, type === 'error' ? 'error' : 'info');
        if (!message) return;
        // The console prints a one-time link to make its first admin.
        const setup = /https?:\/\/\S+\/setup#\S+/.exec(message);
        if (setup) serverState.consoleSetup = setup[0];
        const log = { timestamp: Date.now(), message, type, level };
        serverState.logs.push(log);
        if (serverState.logs.length > MAX_LOG_LINES) {
          serverState.logs.shift();
        }
        getMainWindow()?.webContents.send('server-log', { serverId: config.id, log });
      };
      // In the tracing form, so it shows as a warning without a prefix.
      for (const note of notes) addLog(`${new Date().toISOString()} WARN ${note}`, 'stderr');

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
        leftovers().forget(proc.pid);
        addLog(`Process exited with code ${code}`, code === 0 ? 'info' : 'error');
        serverState.status = code === 0 ? 'stopped' : 'error';
        // A restart may have started the next one under this id already:
        // that one's status and devices are not this one's to end.
        if (runningServers.get(config.id) !== serverState) return;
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
      const closed = new Promise((resolve) => proc.once('close', resolve));
      // Why it stopped: the last error or warning it printed, not the
      // exit line the app adds.
      const reason = () => {
        const said = serverState.logs.filter((l) => !l.message.startsWith('Process exited'));
        const last = said.filter((l) => l.level === 'error' || l.level === 'warning').pop() ?? said.filter((l) => l.type === 'stderr').pop();
        return last ? last.message : `exit code ${proc.exitCode}`;
      };
      waitForPort(dialHost, parseInt(port), { stopped: exited, timeoutMs: 20000 }).then(async (open) => {
        if (exited()) {
          // Its last lines may still be on their way.
          await Promise.race([closed, new Promise((r) => setTimeout(r, 500))]);
          reject(new Error(`The Studio stopped while starting: ${reason()}`));
          return;
        }
        if (!open) {
          // Running, but not where the app and its devices look for it.
          proc.kill('SIGTERM');
          reject(new Error(`The Studio did not answer on port ${port} within 20 seconds${serverState.logs.length ? `: ${reason()}` : ''}`));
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
  const live = [...runningServers.values()].filter((s) => s.status !== 'error' && s.status !== 'stopped');
  const taken = namespaceTaken(config, live.map((s) => s.config));
  if (taken) throw new Error(taken);
  const { request, port, log } = bridgeSpec(config);
  if (!isBridgeReady()) throw new Error('Bridge service not ready');
  await createBridgeOnService({ type: 'create_bridge', id: config.id, ...request });
  return createBridgeServer(config, log, port);
}

async function startServer(config) {
  const serverType = config.type || config.protocol || 'clasp';
  const serverId = config.id || Date.now().toString();
  config.id = serverId;
  // A router saved without a type is still one: devices look routers up by
  // type (router-lookup.js).
  config.type = serverType;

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

/** How long a Studio has to stop before it is killed. */
const STOP_GRACE_MS = 5000;

/** Resolves true when `proc` has exited, false after `ms` if it has not. */
function exited(proc, ms) {
  if (proc.exitCode !== null || proc.signalCode !== null) return Promise.resolve(true);
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    proc.once('exit', () => {
      clearTimeout(timer);
      resolve(true);
    });
  });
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
    // The relay closes its sessions and writes its state file before it
    // exits (a Studio drains for at most 3 seconds, relay-args.js): killed
    // sooner, the last changes are lost.
    if (!(await exited(server.process, STOP_GRACE_MS))) {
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

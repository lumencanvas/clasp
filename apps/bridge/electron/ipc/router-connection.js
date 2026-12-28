const WebSocket = require('ws');
const {
  runningServers, claspMonitors, bridgeRouterConnections,
  circuitBreakers, getMainWindow,
} = require('./state');
const { MSG, PROTOCOL_VERSION, encodeClaspFrame, decodeClaspFrame } = require('./clasp-protocol');
const { CircuitBreaker, calculateBackoffDelay } = require('./circuit-breaker');
const { ErrorType } = require('./error-classifier');
const { persistLog } = require('./logging');
const { directionOf } = require('./connection-io');
const { findRouter } = require('./router-lookup');
const { createEchoes } = require('./echoes');
const { subscribeMessage, deliverToBridge, reportRefused } = require('./router-delivery');
const { sendSignal } = require('./signal-batch');

// Connection attempts under way, per running connection: a retry and its
// router coming back can both ask for one.
const attempts = new WeakMap();

/** Connect a connection to the router it was given. False when it cannot. */
function connectBridgeToRouter(bridgeId) {
  const bridge = runningServers.get(bridgeId);
  if (!bridge) return Promise.resolve(false);
  if (!attempts.has(bridge)) {
    attempts.set(bridge, connectBridge(bridgeId, bridge).finally(() => attempts.delete(bridge)));
  }
  return attempts.get(bridge);
}

async function connectBridge(bridgeId, bridge) {
  const { router, error } = findRouter(bridge.config?.routerId);
  if (error) {
    getMainWindow()?.webContents.send('bridge-router-status', { bridgeId, connected: false, error });
    return false;
  }

  if (bridgeRouterConnections.has(bridgeId)) {
    try {
      const conn = bridgeRouterConnections.get(bridgeId);
      if (conn.ws) conn.ws.close();
    } catch (e) { /* ignore */ }
  }

  return new Promise((resolve) => {
    const ws = new WebSocket(router.url);
    ws.binaryType = 'nodebuffer';
    let connected = false;
    let welcomed = false;
    let resolved = false;

    const connection = {
      ws,
      routerId: router.id,
      routerAddress: router.url,
      token: router.token,
      welcomed: false,
      echoes: createEchoes(),
      restored: new Map(), // address -> snapshot value already sent out
    };

    ws.on('open', () => {
      connected = true;
      if (runningServers.get(bridgeId) !== bridge) {
        // Stopped or edited meanwhile.
        resolved = true;
        ws.terminate();
        resolve(false);
        return;
      }
      bridgeRouterConnections.set(bridgeId, connection);

      const helloMsg = {
        type: MSG.HELLO,
        version: PROTOCOL_VERSION,
        name: `Bridge ${bridgeId}`,
        // `bridge` counts it with the bridges on a relay's console.
        features: ['param', 'event', 'stream', 'bridge'],
      };
      if (router.token) helloMsg.token = router.token;
      ws.send(encodeClaspFrame(helloMsg));
    });

    ws.on('message', (data) => {
      try {
        const buffer = Buffer.from(data);
        const msg = decodeClaspFrame(buffer);

        if (msg.type === MSG.WELCOME) {
          welcomed = true;
          connection.welcomed = true;
          const mainWindow = getMainWindow();
          if (mainWindow) {
            mainWindow.webContents.send('bridge-router-status', {
              bridgeId,
              connected: true,
              routerId: router.id,
              routerAddress: router.url,
            });
          }
          // Values set under the bridge's namespace go out through it.
          const subscribe = subscribeMessage(bridge.config);
          if (subscribe) ws.send(encodeClaspFrame(subscribe));
          if (!resolved) { resolved = true; resolve(true); }
          return;
        }

        if (msg.type === MSG.ERROR) {
          const errorCode = msg.code || 0;
          const errorMessage = msg.message || 'Unknown error';
          if (welcomed) {
            // One refused message (a scope, a lock), not the connection.
            reportRefused(bridgeId, connection, msg);
            return;
          }
          if (errorCode >= 300 && errorCode < 400) {
            ws.close();
            bridgeRouterConnections.delete(bridgeId);
            const mainWindow = getMainWindow();
            if (mainWindow) {
              mainWindow.webContents.send('bridge-router-status', {
                bridgeId,
                connected: false,
                error: `Authentication failed: ${errorMessage}`,
              });
            }
            if (!resolved) { resolved = true; resolve(false); }
            return;
          }
        }

        if (msg.type === MSG.PING) {
          ws.send(encodeClaspFrame({ type: MSG.PONG }));
          return;
        }

        deliverToBridge(bridgeId, connection, msg);
      } catch (e) {
        console.error(`Bad message from the router for bridge ${bridgeId}:`, e);
      }
    });

    ws.on('error', (err) => {
      if (!connected) {
        bridgeRouterConnections.delete(bridgeId);
        const mainWindow = getMainWindow();
        if (mainWindow) {
          mainWindow.webContents.send('bridge-router-status', {
            bridgeId,
            connected: false,
            error: err.message,
          });
        }
        if (!resolved) { resolved = true; resolve(false); }
      }
    });

    ws.on('close', () => {
      const existingConn = bridgeRouterConnections.get(bridgeId);
      if (existingConn && existingConn.ws === ws) {
        bridgeRouterConnections.delete(bridgeId);
        const mainWindow = getMainWindow();
        if (mainWindow) {
          mainWindow.webContents.send('bridge-router-status', {
            bridgeId,
            connected: false,
            error: 'Connection closed',
          });
        }

        let circuitBreaker = circuitBreakers.get(bridgeId);
        if (!circuitBreaker) {
          circuitBreaker = new CircuitBreaker({
            failureThreshold: 3,
            resetTimeout: 30000,
            maxRetries: 10,
          });
          circuitBreakers.set(bridgeId, circuitBreaker);
        }

        circuitBreaker.recordFailure();

        persistLog('warn', 'Bridge disconnected from router', {
          bridgeId,
          routerId: router.id,
          errorType: ErrorType.NETWORK,
          circuitState: circuitBreaker.getState(),
          retryCount: circuitBreaker.getRetryCount(),
        });

        if (circuitBreaker.shouldRetry()) {
          const delay = calculateBackoffDelay(
            circuitBreaker.getRetryCount(), 1000, 30000, 0.2
          );

          persistLog('info', 'Scheduling reconnection attempt', {
            bridgeId, delay, attempt: circuitBreaker.getRetryCount(),
          });

          setTimeout(() => {
            const server = runningServers.get(router.id);
            const br = runningServers.get(bridgeId);
            if (server && server.status === 'running' && br && !bridgeRouterConnections.has(bridgeId)) {
              connectBridgeToRouter(bridgeId).then(success => {
                if (success) {
                  circuitBreaker.recordSuccess();
                  persistLog('info', 'Reconnection successful', { bridgeId });
                }
              }).catch(err => {
                persistLog('error', 'Reconnection failed', { bridgeId, error: err.message });
              });
            }
          }, delay);
        } else {
          persistLog('error', 'Circuit breaker open - stopping reconnection attempts', {
            bridgeId,
            circuitState: circuitBreaker.getState(),
            totalRetries: circuitBreaker.getRetryCount(),
          });

          const mainWindow = getMainWindow();
          if (mainWindow) {
            mainWindow.webContents.send('bridge-router-status', {
              bridgeId,
              connected: false,
              error: `Reconnection failed after ${circuitBreaker.getRetryCount()} attempts. Circuit breaker open.`,
              circuitState: circuitBreaker.getState(),
            });
          }
        }
      }
    });

    setTimeout(() => {
      if (resolved) return;
      if (!connected || !welcomed) {
        resolved = true;
        if (ws) ws.terminate();
        bridgeRouterConnections.delete(bridgeId);
        const mainWindow = getMainWindow();
        if (mainWindow) {
          mainWindow.webContents.send('bridge-router-status', {
            bridgeId,
            connected: false,
            error: 'Connection timeout',
          });
        }
        resolve(false);
      }
    }, 5000);
  });
}

/** Connect the connections that use `routerId` and have lost it or wait for it. */
function connectWaitingBridges(routerId) {
  for (const [bridgeId, server] of runningServers) {
    if (server.config?.type === 'clasp' || server.config?.routerId !== routerId) continue;
    if (bridgeRouterConnections.has(bridgeId)) continue;
    connectBridgeToRouter(bridgeId).catch((err) => {
      console.error(`Failed to connect bridge ${bridgeId} to its router:`, err);
    });
  }
}

/** Close every connection to a router that stopped or was removed. */
function dropBridgesOf(routerId, error) {
  for (const [bridgeId, conn] of bridgeRouterConnections) {
    if (conn.routerId !== routerId) continue;
    bridgeRouterConnections.delete(bridgeId);
    try { conn.ws.close(); } catch (e) { /* ignore */ }
    getMainWindow()?.webContents.send('bridge-router-status', { bridgeId, connected: false, error });
  }
}

/**
 * Send what a bridge received to the router: a SET, or a PUBLISH for an
 * event or stream (`signalType`), which the router does not keep.
 */
function forwardSignalToRouter(bridgeId, address, value, signalType = null) {
  const connection = bridgeRouterConnections.get(bridgeId);
  if (!connection || !connection.welcomed) return false;
  if (connection.ws.readyState !== 1) return false;

  const server = runningServers.get(bridgeId);
  if (server && !directionOf(server.config).input) return false;

  try {
    // The router sends a SET back to its writer, but not a PUBLISH.
    if (!signalType) connection.echoes.sent(address, value);
    connection.ws.send(encodeClaspFrame(signalType
      ? { type: MSG.PUBLISH, address, signal: signalType, value }
      : { type: MSG.SET, address, value }));
    return true;
  } catch (e) {
    console.error(`Failed to forward signal to router for bridge ${bridgeId}:`, e);
    return false;
  }
}

async function createClaspMonitor(serverId, wsUrl, token = null) {
  if (claspMonitors.has(serverId)) {
    try { claspMonitors.get(serverId).close(); } catch (e) { /* ignore */ }
  }

  return new Promise((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    ws.binaryType = 'nodebuffer';
    let connected = false;
    let welcomed = false;

    ws.on('open', () => {
      connected = true;
      claspMonitors.set(serverId, ws);

      const helloMsg = {
        type: MSG.HELLO,
        version: PROTOCOL_VERSION,
        name: 'CLASP Bridge Monitor',
        features: ['param', 'event', 'stream'],
      };
      if (token) helloMsg.token = token;
      ws.send(encodeClaspFrame(helloMsg));
    });

    ws.on('message', (data) => {
      try {
        const buffer = Buffer.from(data);
        const msg = decodeClaspFrame(buffer);

        if (msg.type === MSG.WELCOME) {
          welcomed = true;
          ws.welcomed = true; // route-output.js sends through it
          ws.send(encodeClaspFrame({
            type: MSG.SUBSCRIBE,
            id: 1,
            pattern: '/**',
            types: ['param', 'event', 'stream'],
          }));
          resolve(ws);
          return;
        }

        if (msg.type === MSG.ERROR) {
          const errorCode = msg.code || 0;
          const errorMessage = msg.message || 'Unknown error';
          // After WELCOME it is one refused message: a scoped token may not
          // read /**, and connections can still use the router.
          if (!welcomed && errorCode >= 300 && errorCode < 400) {
            ws.close();
            claspMonitors.delete(serverId);
            const mainWindow = getMainWindow();
            mainWindow?.webContents.send('server-status', {
              id: serverId,
              status: 'error',
              error: `Authentication failed: ${errorMessage}`,
            });
            reject(Object.assign(new Error(`Authentication failed: ${errorMessage}`), { refused: true }));
            return;
          }
          console.error(`CLASP error from server ${serverId}: ${errorCode} - ${errorMessage}`);
          return;
        }

        if (msg.type === MSG.PING) {
          ws.send(encodeClaspFrame({ type: MSG.PONG }));
          return;
        }

        if (msg.type === MSG.SET || msg.type === MSG.PUBLISH) {
          const serverInfo = runningServers.get(serverId);
          if (serverInfo && serverInfo.stats) {
            serverInfo.stats.messagesIn++;
            serverInfo.stats.lastActivity = Date.now();
          }

          const signal = {
            bridgeId: serverId,
            address: msg.address || '/',
            value: msg.value !== undefined ? msg.value : msg.payload,
            protocol: 'clasp',
            serverName: serverInfo?.config?.name || 'CLASP Server',
            serverPort: serverInfo?.port,
          };

          const mainWindow = getMainWindow();
          // In batches (signal-batch.js); a PUBLISH is an event or stream.
          sendSignal(getMainWindow, signal, msg.type === MSG.PUBLISH);

          const bridgeSvc = require('./bridge-service');
          if (bridgeSvc.isLearnModeActive() && bridgeSvc.getLearnModeTarget()) {
            mainWindow?.webContents.send('learned-signal', {
              ...signal,
              target: bridgeSvc.getLearnModeTarget(),
            });
          }
        }

        if (msg.type === MSG.SNAPSHOT && msg.params) {
          const serverInfo = runningServers.get(serverId);
          for (const param of msg.params) {
            sendSignal(getMainWindow, {
              bridgeId: serverId,
              address: param.address,
              value: param.value,
              // Held from before: shown, never sent on to a PLC (useRoutes).
              held: true,
              protocol: 'clasp',
              serverName: serverInfo?.config?.name || 'CLASP Server',
              serverPort: serverInfo?.port,
            });
          }
        }
      } catch (e) { /* decode error */ }
    });

    ws.on('error', (err) => {
      if (!connected) reject(err);
    });

    ws.on('close', () => {
      if (claspMonitors.get(serverId) === ws) claspMonitors.delete(serverId);
      if (!welcomed) reject(new Error('The router closed the connection'));
    });

    setTimeout(() => {
      if (!welcomed) {
        ws.terminate();
        reject(new Error('Connection timeout'));
      }
    }, 5000);
  });
}

module.exports = {
  connectBridgeToRouter,
  connectWaitingBridges,
  dropBridgesOf,
  forwardSignalToRouter,
  createClaspMonitor,
};

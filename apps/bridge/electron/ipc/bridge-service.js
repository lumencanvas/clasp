const { spawn } = require('child_process');
const readline = require('readline');
const {
  getMainWindow, getBridgeService, setBridgeService,
  setBridgeReady, isBridgeReady, runningServers, setBridgeProtocols,
} = require('./state');
const { persistLog } = require('./logging');
const { getBinaryPath } = require('./paths');
const { createReplyTracker } = require('./replies');
const { createRequestTracker } = require('./requests');
const { sendSignal } = require('./signal-batch');

const createReplies = createReplyTracker();
const signalReplies = createRequestTracker();

let learnModeActive = false;
let learnModeTarget = null;

function sendToBridge(message) {
  const bridgeService = getBridgeService();
  if (bridgeService && bridgeService.stdin) {
    const json = JSON.stringify(message);
    bridgeService.stdin.write(json + '\n');
  }
}

/**
 * Ask the service to create a bridge and wait for its answer. Resolves with
 * the bridge info; rejects with the service's error, so a connection that
 * failed to start shows the error instead of running.
 */
function createBridgeOnService(message) {
  return createReplies.wait(message.id, () => sendToBridge(message));
}

/**
 * Send a value out through a bridge's protocol. Resolves when the bridge
 * sent it; rejects with the service's error.
 */
function sendSignalToBridge(bridgeId, address, value, held = false) {
  return signalReplies.request((requestId) => {
    if (!getBridgeService()?.stdin) throw new Error('The bridge service is not running');
    sendToBridge({
      type: 'send_signal', bridge_id: bridgeId, address, value: value ?? null, request_id: requestId,
      ...(held ? { held: true } : {}),
    });
  });
}

/** The MIDI ports as the service's MIDI bridge sees them: names, in and out. */
function listMidiPortsFromService() {
  return signalReplies.request((requestId) => {
    if (!getBridgeService()?.stdin) throw new Error('The bridge service is not running');
    sendToBridge({ type: 'list_midi_ports', request_id: requestId });
  });
}

// The service gives a look at most 30 s, connecting included.
const BROWSE_TIMEOUT_MS = 35000;

/**
 * Look through an industrial device (an OPC UA server, a Logix controller,
 * a BACnet device) at `at`, its top when absent: what clasp_industrial::browse finds.
 */
function browseOnService({ protocol, addr, options, at }) {
  return signalReplies.request((requestId) => {
    if (!getBridgeService()?.stdin) throw new Error('The bridge service is not running');
    sendToBridge({ type: 'browse', request_id: requestId, protocol, addr, options, at: at ?? null });
  }, BROWSE_TIMEOUT_MS);
}

/** The points an IED's SCL file gives, as the IEC 61850 gateway makes them. */
function sclPointsOnService({ scl, ied, protocol }) {
  return signalReplies.request((requestId) => {
    if (!getBridgeService()?.stdin) throw new Error('The bridge service is not running');
    sendToBridge({ type: 'scl_points', request_id: requestId, scl, ied: ied || null, protocol: protocol || null });
  });
}

function handleBridgeMessage(message) {
  if (signalReplies.handle(message)) return;
  const mainWindow = getMainWindow();

  switch (message.type) {
    case 'ok':
      createReplies.handle(message);
      break;

    case 'error':
      if (!createReplies.handle(message)) {
        console.error(`[bridge-service] ${message.message}`);
      }
      break;

    case 'ready':
      console.log('[bridge-service] Bridge service is now ready!');
      setBridgeProtocols(message.protocols);
      setBridgeReady(true);
      if (mainWindow) {
        mainWindow.webContents.send('bridge-ready', true);
        mainWindow.webContents.send('bridge-protocols', message.protocols ?? null);
      }
      break;

    case 'signal': {
      let serverMeta = null;
      if (message.bridge_id) {
        const server = runningServers.get(message.bridge_id);
        if (server) {
          if (server.stats) {
            server.stats.messagesIn++;
            server.stats.lastActivity = Date.now();
          }
          serverMeta = {
            protocol: server.config?.type || 'unknown',
            serverName: server.config?.name || server.config?.claspName || server.config?.type?.toUpperCase() || 'Unknown',
            port: server.port || server.config?.port || null,
            address: server.config?.address || server.config?.claspAddress || null,
          };
        }
      }

      // Forward signal to CLASP router if bridge has 'internal' target
      if (message.bridge_id) {
        const server = runningServers.get(message.bridge_id);
        if (server && server.config?.target_addr === 'internal') {
          const { forwardSignalToRouter } = require('./router-connection');
          forwardSignalToRouter(
            message.bridge_id, message.address, message.value, message.signal_type
          );
        }
      }

      // In batches (signal-batch.js); an event or stream is kept whole.
      sendSignal(getMainWindow, {
        bridgeId: message.bridge_id,
        address: message.address,
        value: message.value,
        protocol: serverMeta?.protocol || message.protocol || 'unknown',
        serverName: serverMeta?.serverName || null,
        serverPort: serverMeta?.port || null,
        serverAddress: serverMeta?.address || null,
      }, !!message.signal_type);
      break;
    }

    case 'bridge_event': {
      if (message.bridge_id) {
        const server = runningServers.get(message.bridge_id);
        if (server && server.stats) {
          if (message.event === 'connected') {
            server.stats.connections++;
          } else if (message.event === 'error') {
            server.stats.errors++;
            server.stats.lastError = Date.now();
          }
          server.stats.lastActivity = Date.now();
        }
      }

      if (mainWindow) {
        mainWindow.webContents.send('bridge-event', {
          bridgeId: message.bridge_id,
          event: message.event,
          data: message.data,
        });
      }
      break;
    }
  }
}

function startBridgeService() {
  const servicePath = getBinaryPath('clasp-service');
  const fs = require('fs');

  if (!fs.existsSync(servicePath)) {
    console.error(`Bridge service binary not found at: ${servicePath}`);
    console.error('Please build it with: cargo build --release -p clasp-service');
    return;
  }

  console.log(`Starting bridge service from: ${servicePath}`);

  try {
    const proc = spawn(servicePath, [], {
      stdio: ['pipe', 'pipe', 'pipe'],
    });

    setBridgeService(proc);
    console.log(`Bridge service spawned with PID: ${proc.pid}`);

    const rl = readline.createInterface({
      input: proc.stdout,
      crlfDelay: Infinity,
    });

    rl.on('line', (line) => {
      try {
        const message = JSON.parse(line);
        // Not the signals and their replies: there can be thousands a second.
        if (message.type !== 'signal' && message.request_id == null) {
          console.log(`[bridge-service stdout] ${line}`);
        }
        handleBridgeMessage(message);
      } catch (e) {
        // Non-JSON output
      }
    });

    proc.stderr.on('data', (data) => {
      console.log(`[bridge-service stderr] ${data.toString().trim()}`);
    });

    proc.on('close', (code) => {
      console.log(`Bridge service exited with code: ${code}`);
      createReplies.failAll(`The bridge service exited (code ${code})`);
      signalReplies.failAll(`The bridge service exited (code ${code})`);
      setBridgeService(null);
      setBridgeReady(false);
      setBridgeProtocols(null);
      const mainWindow = getMainWindow();
      if (mainWindow) {
        mainWindow.webContents.send('bridge-ready', false);
      }
    });

    proc.on('error', (err) => {
      console.error('Bridge service error:', err);
      createReplies.failAll(`The bridge service failed: ${err.message}`);
      signalReplies.failAll(`The bridge service failed: ${err.message}`);
      setBridgeService(null);
      setBridgeReady(false);
      setBridgeProtocols(null);
      const mainWindow = getMainWindow();
      if (mainWindow) {
        mainWindow.webContents.send('bridge-ready', false);
      }
    });

    setTimeout(() => {
      if (!isBridgeReady()) {
        console.error('Bridge service did not become ready within 5 seconds');
        const mainWindow = getMainWindow();
        if (mainWindow) {
          mainWindow.webContents.send('bridge-ready', false);
        }
      }
    }, 5000);

  } catch (err) {
    console.error('Failed to start bridge service:', err);
  }
}

/** Ask the service to stop; killed after a second. Resolves once it is gone. */
function stopBridgeService() {
  const bridgeService = getBridgeService();
  if (!bridgeService) return Promise.resolve();
  sendToBridge({ type: 'shutdown' });
  return new Promise((resolve) => {
    const done = () => {
      clearTimeout(timer);
      if (getBridgeService() === bridgeService) setBridgeService(null);
      resolve();
    };
    const timer = setTimeout(() => {
      try { bridgeService.kill(); } catch (e) { /* gone */ }
      done();
    }, 1000);
    if (bridgeService.exitCode !== null) done();
    else bridgeService.once('exit', done);
  });
}

function setLearnMode(active, target = null) {
  learnModeActive = active;
  learnModeTarget = target;
}

function isLearnModeActive() {
  return learnModeActive;
}

function getLearnModeTarget() {
  return learnModeTarget;
}

module.exports = {
  sendToBridge,
  createBridgeOnService,
  sendSignalToBridge,
  listMidiPortsFromService,
  browseOnService,
  sclPointsOnService,
  handleBridgeMessage,
  startBridgeService,
  stopBridgeService,
  setLearnMode,
  isLearnModeActive,
  getLearnModeTarget,
};

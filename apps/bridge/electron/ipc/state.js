// Shared mutable state for all IPC modules
// Single source of truth for runtime state across the electron main process

let mainWindow = null;

const runningServers = new Map(); // id -> { process, config, status, logs, stats, port, tokenFilePath }
const claspMonitors = new Map(); // serverId -> WebSocket
const bridgeRouterConnections = new Map(); // bridgeId -> { ws, routerId, routerAddress, token, welcomed }
const circuitBreakers = new Map(); // bridgeId -> CircuitBreaker

const MAX_LOG_LINES = 500;

let bridgeService = null;
let bridgeReady = false;
// Protocols the running bridge service was built with, from its ready
// message. null until it is ready, or for a service too old to say.
let bridgeProtocols = null;

const state = {
  devices: [],
  bridges: [],
};

function getMainWindow() {
  return mainWindow;
}

function setMainWindow(win) {
  mainWindow = win;
}

function getBridgeService() {
  return bridgeService;
}

function setBridgeService(proc) {
  bridgeService = proc;
}

function isBridgeReady() {
  return bridgeReady;
}

function setBridgeReady(ready) {
  bridgeReady = ready;
}

function getBridgeProtocols() {
  return bridgeProtocols;
}

function setBridgeProtocols(protocols) {
  bridgeProtocols = Array.isArray(protocols) ? protocols : null;
}

module.exports = {
  runningServers,
  claspMonitors,
  bridgeRouterConnections,
  circuitBreakers,
  MAX_LOG_LINES,
  state,
  getMainWindow,
  setMainWindow,
  getBridgeService,
  setBridgeService,
  isBridgeReady,
  setBridgeReady,
  getBridgeProtocols,
  setBridgeProtocols,
};

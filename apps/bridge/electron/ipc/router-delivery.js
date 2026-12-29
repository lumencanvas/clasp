// From the router to a bridge's protocol: subscribe to the bridge's
// namespace and hand what arrives to the bridge service.

const { runningServers, getMainWindow } = require('./state');
const { MSG } = require('./clasp-protocol');
const { namespaceOf, directionOf, isUnder } = require('./connection-io');
const { sendSignalToBridge } = require('./bridge-service');
const { valueKey } = require('./echoes');
const { sendsHeldValues } = require('./industrial');

/** The SUBSCRIBE for a bridge, or null when it does not send. */
function subscribeMessage(config) {
  if (!directionOf(config).output) return null;
  return {
    type: MSG.SUBSCRIBE,
    id: 1,
    pattern: `${namespaceOf(config)}/**`,
    types: ['param', 'event', 'stream'],
  };
}

/** The router refused one message (a scope, a lock); the first is logged. */
function reportRefused(bridgeId, connection, msg) {
  if (connection.refused) return;
  connection.refused = true;
  logOn(bridgeId, `The router refused a message: ${msg.message || `error ${msg.code}`}`);
}

/** The address and value pairs in a message from the router, in order. */
function signalsIn(msg) {
  switch (msg.type) {
    case MSG.SET:
      return [{ address: msg.address, value: msg.value ?? null }];
    case MSG.PUBLISH:
      return [{
        address: msg.address,
        value: msg.value ?? msg.payload ?? msg.samples?.[msg.samples.length - 1] ?? null,
      }];
    case MSG.SNAPSHOT:
      return (msg.params || []).map((p) => ({
        address: p.address, value: p.value ?? null, revision: p.revision,
      }));
    case MSG.BUNDLE:
      return (msg.messages || []).flatMap(signalsIn);
    default:
      return [];
  }
}

/** Add a line to a connection's log, which the Logs tab shows. */
function logOn(bridgeId, message) {
  console.error(`[${bridgeId}] ${message}`);
  const log = { timestamp: Date.now(), message, type: 'error' };
  runningServers.get(bridgeId)?.logs?.push(log);
  getMainWindow()?.webContents.send('server-log', { serverId: bridgeId, log });
}

/** Count a delivery failure on the connection; the first one is logged. */
function reportFailure(bridgeId, connection, address, err) {
  const server = runningServers.get(bridgeId);
  if (server?.stats) {
    server.stats.errors++;
    server.stats.lastError = Date.now();
  }
  if (connection.outputFailed) return;
  connection.outputFailed = true;
  logOn(bridgeId, `Could not send ${address}: ${err.message} (further failures only count as errors)`);
}

/**
 * What of `msg` goes out through a bridge of `config`: what is under its
 * namespace, less the values the bridge itself just set coming back
 * (`connection.echoes`). A gateway to equipment that keeps its own state,
 * such as a PLC, is given what the router held from before marked `held`:
 * a setpoint held from before a restart is not a request to write it, and
 * the gateway only uses it to clear quality left from an earlier run. A
 * held value
 * also never uses up the record of what the bridge sent, so the SET coming
 * back after it is still known as an echo. The bridge host's rule
 * (crates/clasp-bridge-host/src/forward.rs).
 */
function toDeliver(config, connection, msg) {
  if (!directionOf(config).output) return [];
  const held = msg.type === MSG.SNAPSHOT;
  // Held values go to a gateway as held, to anything else as values.
  const markHeld = held && !sendsHeldValues(config);
  const namespace = namespaceOf(config);
  const out = [];
  for (const { address, value, revision } of signalsIn(msg)) {
    // The snapshot after WELCOME holds every address the token may read.
    if (!isUnder(namespace, address)) continue;
    if (held) {
      // That snapshot and the one after SUBSCRIBE overlap.
      const key = `${revision}:${valueKey(value)}`;
      if (connection.restored.get(address) === key) continue;
      connection.restored.set(address, key);
    } else if (connection.echoes.isEcho(address, value)) {
      continue;
    }
    out.push(markHeld ? { address, value, held: true } : { address, value });
  }
  return out;
}

/** Send what `msg` carries for this bridge out through its protocol. */
function deliverToBridge(bridgeId, connection, msg) {
  const server = runningServers.get(bridgeId);
  if (!server) return;
  for (const { address, value, held } of toDeliver(server.config, connection, msg)) {
    sendSignalToBridge(bridgeId, address, value, held).then(
      () => {
        server.stats.messagesOut++;
        server.stats.lastActivity = Date.now();
      },
      (err) => reportFailure(bridgeId, connection, address, err)
    );
  }
}

module.exports = { subscribeMessage, signalsIn, toDeliver, reportRefused, deliverToBridge };

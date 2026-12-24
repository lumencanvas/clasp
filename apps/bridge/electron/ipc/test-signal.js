// The Test tab's signals: sent straight to a connection's bridge, and
// reported as sent only when the bridge says so.

const { runningServers, isBridgeReady } = require('./state');
const { sendSignalToBridge } = require('./bridge-service');
const {
  namespaceOf, underNamespace, directionOf, noOutputReason, addressProblem,
} = require('./connection-io');

/** The connection to test: the one named, else a running one of `protocol`. */
function findConnection(bridgeId, protocol) {
  if (bridgeId != null) {
    const server = runningServers.get(bridgeId);
    return server ? [bridgeId, server] : null;
  }
  const all = [...runningServers].filter(([, s]) => s.config?.type === protocol);
  return all.find(([, s]) => directionOf(s.config).output) || all[0] || null;
}

/** Send one signal. Answers `{ success, address }` or `{ success, error }`. */
async function sendTestSignal({ bridgeId, protocol, signalAddress, value }) {
  if (!isBridgeReady()) return { success: false, error: 'Bridge service not ready' };
  const found = findConnection(bridgeId, protocol);
  if (!found) return { success: false, error: `No running ${protocol || ''} connection`.replace('  ', ' ') };

  const [id, server] = found;
  if (!directionOf(server.config).output) {
    return { success: false, error: noOutputReason(server.config) };
  }
  if (!signalAddress) return { success: false, error: 'No signal address' };
  const address = underNamespace(namespaceOf(server.config), signalAddress);
  const problem = addressProblem(server.config, address);
  if (problem) return { success: false, error: problem };

  try {
    await sendSignalToBridge(id, address, value);
  } catch (e) {
    if (server.stats) {
      server.stats.errors++;
      server.stats.lastError = Date.now();
    }
    return { success: false, error: e.message };
  }
  if (server.stats) {
    server.stats.messagesOut++;
    server.stats.lastActivity = Date.now();
  }
  return { success: true, address };
}

/** Send several. `success` only when every one was sent. */
async function sendTestSignals(signals) {
  const results = await Promise.all(signals.map(sendTestSignal));
  const failed = results.filter((r) => !r.success);
  return {
    success: failed.length === 0,
    sent: results.length - failed.length,
    ...(failed.length ? { error: failed[0].error } : {}),
  };
}

module.exports = { sendTestSignal, sendTestSignals };

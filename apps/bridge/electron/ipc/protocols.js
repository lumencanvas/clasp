// Which protocols the bridge service can run. Every protocol but clasp runs
// in the service, and a build of it may leave some out.

/**
 * Throw if `serverType` runs in the bridge service and `built` (the list
 * from the service's ready message) does not include it. A null `built`
 * means the service did not say, so nothing is refused.
 */
function assertProtocolBuilt(serverType, built) {
  if (serverType === 'clasp' || !Array.isArray(built)) return;
  if (!built.includes(serverType)) {
    throw new Error(
      `This build of the bridge service does not include ${serverType}. ` +
      `It supports: ${built.join(', ') || 'none'}.`
    );
  }
}

/** The create_bridge config for a DMX connection from the app's form. */
function dmxBridgeConfig(config) {
  return {
    universe: config.universe || 0,
    interface: config.dmxInterface || 'enttec-pro',
    refresh_rate: config.refreshRate || 40,
  };
}

module.exports = { assertProtocolBuilt, dmxBridgeConfig };

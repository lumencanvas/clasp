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

/**
 * The create_bridge config for a DMX connection from the app's form. A
 * connection saved before the interface could be chosen has none and stays
 * virtual, as it ran then; the form gives new connections an interface.
 */
function dmxBridgeConfig(config) {
  return {
    universe: config.universe || 0,
    interface: config.dmxInterface || 'virtual',
    refresh_rate: config.refreshRate || 40,
  };
}

/**
 * The create_bridge config for an MQTT connection from the app's form.
 * Credentials are sent only when the form's authentication is on.
 */
function mqttBridgeConfig(config) {
  const out = {
    topics: config.topics && config.topics.length ? config.topics : ['#'],
    qos: config.qos || 0,
    keep_alive: config.keepAlive || 60,
  };
  if (config.clientId) out.client_id = config.clientId;
  if (config.authEnabled && config.username) {
    out.username = config.username;
    out.password = config.password || '';
  }
  return out;
}

module.exports = { assertProtocolBuilt, dmxBridgeConfig, mqttBridgeConfig };

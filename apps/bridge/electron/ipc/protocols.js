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

/** `host:port`, bracketing a bare IPv6 host. */
function hostPort(host, port) {
  return host.includes(':') && !host.startsWith('[') ? `[${host}]:${port}` : `${host}:${port}`;
}

/**
 * The source address and create_bridge config for an sACN connection from
 * the app's form. The form's universe list wins; a connection saved before
 * the list existed keeps its single universe (default 1). The receive
 * address is the advanced bind address, else the form's host, else the
 * older `bind` field.
 */
function sacnBridgeSpec(config) {
  const universes = Array.isArray(config.universes) && config.universes.length
    ? config.universes
    : [config.universe || 1];
  const host = config.bindAddress || config.host || config.bind || '0.0.0.0';
  const out = {
    universes,
    priority: config.priority ?? 100,
    multicast: config.multicast ?? true,
  };
  // receiver (the service's default), sender or bidirectional.
  if (config.mode) out.mode = config.mode;
  if (config.sourceName) out.source_name = config.sourceName;
  if (Array.isArray(config.unicastDestinations) && config.unicastDestinations.length) {
    out.unicast_destinations = config.unicastDestinations;
  }
  return { source_addr: hostPort(host, config.port || 5568), config: out };
}

/**
 * The Art-Net listen address from the app's form (host and port), or the
 * older `bind` field (`ip:port`) of a connection saved before the form had
 * them.
 */
function artnetAddr(config) {
  if (config.bind) return config.bind;
  // Port 0 asks the system for a free port: an output that only sends,
  // so it does not take 6454 from a desk input on the same computer.
  const port = config.port === 0 || config.port === '0' ? 0 : config.port || 6454;
  return hostPort(config.host || '0.0.0.0', port);
}

/**
 * `bridgeConfig` plus the CLASP namespace from the app's form (its
 * advanced Namespace field), when it has one. The service adds a missing
 * leading slash and refuses wildcards. Not for Socket.IO, whose form field
 * is the Socket.IO namespace (`socketIoBridgeConfig`).
 */
function withNamespace(bridgeConfig, config) {
  const namespace = String(config.namespace || '').trim();
  // `/` alone means the bridge's default (the OSC form showed it as its value).
  return namespace.replace(/\/+$/, '') ? { ...bridgeConfig, namespace } : bridgeConfig;
}

/** The create_bridge config for a Socket.IO connection from the app's form. */
function socketIoBridgeConfig(config) {
  const namespace = String(config.namespace || '').trim();
  return {
    ...(namespace ? { sio_namespace: namespace } : {}),
    ...(config.token ? { auth: { token: config.token } } : {}),
  };
}

/**
 * The WebSocket address: what to listen on, or in client mode the server to
 * connect to, from the form's host and port. `address` is from a connection
 * saved or imported without them. A host that is a whole URL is used as is.
 */
function webSocketAddr(config) {
  const host = String(config.host || '').trim();
  if (host.includes('://')) return host;
  if (!host && !config.port) return config.address || '0.0.0.0:8080';
  return hostPort(host || '0.0.0.0', config.port || 8080);
}

/** The URL of the Socket.IO server to connect to, from the form. */
function socketIoUrl(config) {
  const host = String(config.host || '').trim();
  const addr = host || config.port
    ? (host.includes('://') ? host : hostPort(host || 'localhost', config.port || 3000))
    : config.address || 'localhost:3000';
  return addr.includes('://') ? addr : `http://${addr}`;
}

/** The MIDI input port the form picked, or the older `device`, or default. */
function midiInput(config) {
  return config.inputPort || config.device || 'default';
}

module.exports = {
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
};

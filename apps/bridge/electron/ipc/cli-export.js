// The current setup as commands: `clasp bridge` for each connection and a
// router command for each router this app runs. Tokens and passwords are
// replaced by placeholders, as commands get pasted into chats and scripts.

const { bridgeSpec } = require('./bridge-spec');
const { listenAddress, routerArgs } = require('./router-args');
const { routerUrl, routerToken } = require('./router-lookup');

const TOKEN = 'YOUR_TOKEN';
const PASSWORD = 'YOUR_PASSWORD';

/** Quote for a POSIX shell, only when needed. */
function quote(arg) {
  const text = String(arg);
  return /^[\w@%+=:,./-]+$/.test(text) ? text : `'${text.replace(/'/g, `'\\''`)}'`;
}

/** An address without the credentials a URL can carry. */
function withoutSecrets(address) {
  return String(address)
    .replace(/(:\/\/[^/@:]*):[^/@]*@/, `$1:${PASSWORD}@`)
    .replace(/([?&][^=&]*(?:token|key|secret|pass|auth)[^=&]*=)[^&]*/gi, `$1${TOKEN}`);
}

/** The text `-o key=` takes for `value`: text that reads as JSON is quoted. */
function optionText(value) {
  if (typeof value !== 'string') return JSON.stringify(value);
  try {
    JSON.parse(value);
    return JSON.stringify(value);
  } catch {
    return value;
  }
}

function safeOptions(options) {
  const out = { ...options };
  if (out.password) out.password = PASSWORD;
  if (out.token) out.token = TOKEN;
  if (out.auth) out.auth = { token: TOKEN };
  return out;
}

/** Arguments for `clasp` that run `connection` against `router`. */
function bridgeArgs(connection, router) {
  const { source, source_addr, target, target_addr, config } = bridgeSpec(connection).request;
  const args = ['bridge', '-b', source, '-a', withoutSecrets(source_addr)];
  if (target === source) args.push('--output', target_addr);
  for (const [key, value] of Object.entries(safeOptions(config))) {
    if (Array.isArray(value) && value.length === 0) continue;
    args.push('-o', `${key}=${optionText(value)}`);
  }
  args.push('-r', withoutSecrets(routerUrl(router.address)));
  if (routerToken(router)) args.push('--token', TOKEN);
  return args;
}

/** Arguments for `clasp-relay`, which has the options the bundled router lacks. */
function relayArgs(r) {
  const { host, port } = listenAddress(r.address);
  const args = ['--host', host, '--ws-port', port];
  const flag = (name, value) => {
    if (value !== undefined && value !== null && value !== '') args.push(name, String(value));
  };
  flag('--name', r.name);
  flag('--max-sessions', r.maxSessions);
  flag('--session-timeout', r.sessionTimeout);
  if (r.authEnabled) {
    flag('--auth-port', r.authPort);
    flag('--auth-db', r.authDb);
    flag('--admin-token', r.adminTokenPath);
    flag('--token-ttl', r.tokenTtl);
    flag('--cors-origin', r.corsOrigin);
  }
  if (r.quicEnabled) {
    flag('--quic-port', r.quicPort);
    flag('--cert', r.certPath);
    flag('--key', r.keyPath);
  }
  if (r.mqttBridgeEnabled) {
    flag('--mqtt-port', r.mqttBridgePort);
    flag('--mqtt-namespace', r.mqttBridgeNamespace);
  }
  if (r.oscBridgeEnabled) {
    flag('--osc-port', r.oscBridgePort);
    flag('--osc-namespace', r.oscBridgeNamespace);
  }
  if (r.noTtl) args.push('--no-ttl');
  else {
    flag('--param-ttl', r.paramTtl);
    flag('--signal-ttl', r.signalTtl);
  }
  if (r.persistEnabled && r.persistPath) {
    flag('--persist', r.persistPath);
    flag('--persist-interval', r.persistInterval);
  }
  if (r.journalEnabled) {
    if (r.journalMemory) args.push('--journal-memory');
    else flag('--journal', r.journalPath);
  }
  if (r.federationEnabled) {
    flag('--federation-hub', r.federationHub && withoutSecrets(r.federationHub));
    flag('--federation-id', r.federationId);
    if (r.federationToken) flag('--federation-token', TOKEN);
  }
  if (r.healthEnabled) flag('--health-port', r.healthPort);
  if (r.metricsEnabled) flag('--metrics-port', r.metricsPort);
  flag('--drain-timeout', r.drainTimeout);
  flag('--rendezvous-port', r.rendezvousPort);
  flag('--rendezvous-ttl', r.rendezvousTtl);
  flag('--rules', r.rulesPath);
  return args;
}

/** What the relay does not do for this router, for a comment. */
function relayGap(r) {
  return routerToken(r) && !(r.authEnabled && r.authPort)
    ? 'clasp-relay takes no fixed token: this one lets anyone in. Add --auth-port and create tokens on it'
    : null;
}

/** The command for a router: what the app runs, else the relay. */
function routerCommand(r) {
  const safe = { ...r, token: r.token && TOKEN };
  try {
    return { args: ['clasp-router', ...routerArgs(safe, 'tokens.txt')] };
  } catch {
    return { args: ['clasp-relay', ...relayArgs(r)], note: relayGap(r) };
  }
}

const comment = (text) => `# ${String(text).replace(/\s+/g, ' ')}`;

function cliText(routers, connections) {
  const lines = [];
  for (const r of routers) {
    if (r.isRemote) continue;
    const { args, note } = routerCommand(r);
    lines.push(comment(r.name || 'Router'));
    if (args[0] === 'clasp-relay') {
      lines.push(comment('Needs a clasp-relay built with --features full, as its Docker image is'));
    }
    if (note) lines.push(comment(note));
    if (args.includes('--token-file')) lines.push(comment('tokens.txt: your tokens, one per line'));
    lines.push(args.map(quote).join(' '), '');
  }
  for (const c of connections) {
    lines.push(comment(c.name || c.type));
    const router = routers.find((r) => r.id === c.routerId);
    if (!router) {
      lines.push(comment('Not exported: no router chosen for it'), '');
      continue;
    }
    try {
      const args = bridgeArgs(c, router);
      if (c.type === 'midi' && !c.outputPort) {
        lines.push(comment('Without --output, clasp bridge also sends to the first MIDI output'));
      }
      lines.push(['clasp', ...args].map(quote).join(' '), '');
    } catch (err) {
      lines.push(comment(`Not exported: ${err.message}`), '');
    }
  }
  return lines.join('\n').trimEnd();
}

/** A docker-compose file running each local router as a relay. */
function dockerText(routers) {
  const lines = ['# docker-compose.yml', 'services:'];
  const names = new Set();
  for (const r of routers) {
    if (r.isRemote) continue;
    const base = String(r.name || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '') || 'clasp-relay';
    let name = base;
    for (let n = 2; names.has(name); n++) name = `${base}-${n}`;
    names.add(name);
    const { port } = listenAddress(r.address);
    // In a container only 0.0.0.0 is reachable through the published ports.
    const args = relayArgs({ ...r, address: `0.0.0.0:${port}` });
    if (r.healthEnabled) args.push('--health-host', '0.0.0.0');
    if (r.metricsEnabled) args.push('--metrics-host', '0.0.0.0');
    const ports = [
      port,
      r.authEnabled && r.authPort,
      r.quicEnabled && r.quicPort && `${r.quicPort}/udp`,
      r.mqttBridgeEnabled && r.mqttBridgePort,
      r.oscBridgeEnabled && r.oscBridgePort && `${r.oscBridgePort}/udp`,
      r.healthEnabled && r.healthPort,
      r.metricsEnabled && r.metricsPort,
    ].filter(Boolean).map((p) => `${parseInt(p, 10)}:${p}`);
    const gap = relayGap(r);
    if (gap) lines.push(`  ${comment(gap)}`);
    lines.push(
      `  ${name}:`,
      '    image: ghcr.io/lumencanvas/clasp-relay',
      `    command: ${JSON.stringify(args)}`,
      `    ports: ${JSON.stringify(ports)}`,
      '    restart: unless-stopped'
    );
  }
  return names.size ? lines.join('\n') : '# No router configured';
}

function exportCommands({ routers = [], connections = [] }) {
  return { cli: cliText(routers, connections), docker: dockerText(routers) };
}

module.exports = { exportCommands, bridgeArgs, relayArgs, quote };

// The current setup as commands: `clasp bridge` for each connection and the
// relay command of each Studio this app runs. Tokens and passwords are
// replaced by placeholders, as commands get pasted into chats and scripts.

const { bridgeSpec } = require('./bridge-spec');
const path = require('path');
const { listenAddress } = require('./router-args');
const { relayArgs: studioArgs, codeOf } = require('./relay-args');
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

/** What each file of a Studio holds, for a comment beside the command. */
const FILES = {
  code: "the Studio's code on one line",
  'rules.json': 'save it from Pro, Rules, Save as a file',
  'app-config.json': 'save it from Pro, Access, Save as a file',
};

/**
 * The Studio as the Bridge runs it: clasp-relay with the arguments of
 * relay-args.js, its files in `dir`, secrets replaced by placeholders.
 */
function routerCommand(r, dir) {
  const code = codeOf(r);
  const safe = {
    ...r,
    token: code ? 'YOUR_CODE' : undefined,
    tokenFileContent: undefined,
    rulesContent: r.useRules ? '{}' : undefined,
    appConfigContent: r.useAppConfig ? '{}' : undefined,
    federationHub: r.federationHub && withoutSecrets(r.federationHub),
    defraUrl: r.defraUrl && withoutSecrets(r.defraUrl),
    federationToken: r.federationToken ? TOKEN : undefined,
  };
  const { args, files, authPort } = studioArgs(safe, dir);
  return { args: ['clasp-relay', ...args], files: files.map((f) => f.path), authPort };
}

/** The relay's features that a Studio's options need, for cargo install. */
function features(args) {
  return args.includes('--announce') ? 'full,announce' : 'full';
}

const comment = (text) => `# ${String(text).replace(/\s+/g, ' ')}`;

function cliText(routers, connections) {
  const lines = [];
  for (const r of routers) {
    if (r.isRemote) continue;
    lines.push(comment(r.name || 'Studio'));
    try {
      const { args, files } = routerCommand(r, 'studio');
      lines.push(comment(`clasp-relay as the Bridge runs it; cargo install clasp-relay --features ${features(args)}`));
      for (const f of files) {
        const name = path.basename(f);
        lines.push(comment(`${f}: ${FILES[name]}${name === 'code' ? ' (the --token of the bridges below)' : ''}`));
      }
      lines.push(args.map(quote).join(' '), '');
    } catch (err) {
      lines.push(comment(`Not exported: ${err.message}`), '');
    }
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
    let run;
    try {
      // In a container only 0.0.0.0 is reachable through the published
      // ports, and mDNS does not leave it.
      run = routerCommand({ ...r, address: `0.0.0.0:${port}`, announce: false }, '/data');
    } catch (err) {
      lines.push(`  ${comment(`${name} not exported: ${err.message}`)}`);
      continue;
    }
    const args = run.args.slice(1);
    if (r.healthEnabled) args.push('--health-host', '0.0.0.0');
    if (r.metricsEnabled) args.push('--metrics-host', '0.0.0.0');
    const ports = [
      port,
      run.authPort,
      r.quicEnabled && `${r.quicPort ?? 7331}/udp`,
      r.mqttBridgeEnabled && (r.mqttBridgePort ?? 1883),
      r.oscBridgeEnabled && `${r.oscBridgePort ?? 8000}/udp`,
      r.healthEnabled && (r.healthPort ?? 8080),
      r.metricsEnabled && (r.metricsPort ?? 9090),
    ].filter(Boolean).map((p) => `${parseInt(p, 10)}:${p}`);
    for (const f of run.files) lines.push(`  ${comment(`./studio/${path.basename(f)}: ${FILES[path.basename(f)]}`)}`);
    lines.push(
      `  ${name}:`,
      '    image: ghcr.io/lumencanvas/clasp-relay',
      `    command: ${JSON.stringify(args)}`,
      `    ports: ${JSON.stringify(ports)}`,
      '    volumes: ["./studio:/data"]',
      '    restart: unless-stopped'
    );
  }
  return names.size ? lines.join('\n') : '# No router configured';
}

function exportCommands({ routers = [], connections = [] }) {
  return { cli: cliText(routers, connections), docker: dockerText(routers) };
}

module.exports = { exportCommands, bridgeArgs, routerCommand, quote };

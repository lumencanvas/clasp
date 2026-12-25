// Which program runs the Studio. The bundled CLASP relay takes every Studio
// option (code, rules, access, memory, MQTT and OSC doors, console); when
// it is missing, as in a development checkout that has not built it, the
// bundled router runs the Studio with the basic options only.
const fs = require('fs');
const path = require('path');
const { app } = require('electron');
const { getBinaryPath, EXE } = require('./paths');
const { relayArgs } = require('./relay-args');
const { routerArgs } = require('./router-args');

function relayPath() {
  const bundled = getBinaryPath('clasp-relay');
  if (fs.existsSync(bundled)) return bundled;
  if (!app.isPackaged) {
    // The relay is its own Cargo workspace, with its own target folder.
    const dev = path.join(__dirname, '..', '..', '..', '..', 'deploy', 'relay', 'target', 'release', 'clasp-relay' + EXE);
    if (fs.existsSync(dev)) return dev;
  }
  return null;
}

/** 'relay' or 'router': what a Studio started now would run on. */
function studioEngine() {
  return relayPath() ? 'relay' : 'router';
}

/**
 * The command to start a Studio from `config`, with the files it reads
 * written first. Throws, naming the option, when one cannot work.
 */
function studioCommand(config) {
  const relay = relayPath();
  if (relay) {
    const dir = path.join(app.getPath('userData'), 'studio', String(config.id).replace(/[^A-Za-z0-9_-]/g, '_'));
    const { args, files, authPort, notes } = relayArgs(config, dir);
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    // A code, rules or access file from an earlier start that this one does
    // not use goes: an old code has no business staying on disk.
    for (const name of ['code', 'rules.json', 'app-config.json']) {
      const p = path.join(dir, name);
      if (!files.some((f) => f.path === p)) fs.rmSync(p, { force: true });
    }
    for (const f of files) fs.writeFileSync(f.path, f.content, { encoding: 'utf8', mode: f.mode });
    // Run in the Studio's folder: the relay still picks up a
    // ./config/chat.json in its working folder, as 4.5 did.
    return { engine: 'relay', command: relay, args, authPort, cwd: dir, tokenFilePath: null, notes };
  }
  let tokenFilePath = null;
  if (config.authEnabled && config.tokenFileContent) {
    // The id comes from the page: only letters, digits, - and _ name a file.
    tokenFilePath = path.join(app.getPath('userData'), 'tokens', `tokens-${String(config.id).replace(/[^A-Za-z0-9_-]/g, '_')}.txt`);
  }
  const args = routerArgs(config, tokenFilePath);
  if (tokenFilePath) {
    fs.mkdirSync(path.dirname(tokenFilePath), { recursive: true, mode: 0o700 });
    fs.writeFileSync(tokenFilePath, config.tokenFileContent, { encoding: 'utf8', mode: 0o600 });
  }
  return { engine: 'router', command: getBinaryPath('clasp-router'), args, tokenFilePath };
}

module.exports = { studioCommand, studioEngine };

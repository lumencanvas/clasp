// The Studios this app started, kept in a file in its profile, so that after
// a crash or a force quit the next launch stops the one left running. It
// would hold the Studio's port, and the app would call it another program.

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

/** Whether `pid` is a Studio engine (the relay or the router) still running. */
function isStudio(pid) {
  try {
    const out = process.platform === 'win32'
      ? execFileSync('tasklist', ['/FI', `PID eq ${pid}`, '/FO', 'CSV', '/NH'], { encoding: 'utf8' })
      : execFileSync('ps', ['-p', String(pid), '-o', 'command='], { encoding: 'utf8' });
    return /clasp-(relay|router)\b/i.test(out);
  } catch {
    return false;
  }
}

/** Leftover Studios recorded in `dir`. */
function createLeftovers(dir, { check = isStudio, kill = (pid) => process.kill(pid, 'SIGTERM') } = {}) {
  const file = path.join(dir, 'studios-running.json');
  const read = () => {
    try {
      const pids = JSON.parse(fs.readFileSync(file, 'utf8'));
      return Array.isArray(pids) ? pids.filter(Number.isInteger) : [];
    } catch {
      return [];
    }
  };
  const write = (pids) => {
    try { fs.writeFileSync(file, JSON.stringify(pids)); } catch { /* a read-only profile */ }
  };

  return {
    remember(pid) {
      if (Number.isInteger(pid)) write([...new Set([...read(), pid])]);
    },
    forget(pid) {
      write(read().filter((p) => p !== pid));
    },
    /** Stop the Studios an earlier run left; the pids that were stopped. */
    stop() {
      const stopped = [];
      for (const pid of read()) {
        // A pid can be reused: stop it only if it is still a Studio.
        if (!check(pid)) continue;
        try { kill(pid); stopped.push(pid); } catch { /* gone meanwhile */ }
      }
      write([]);
      return stopped;
    },
  };
}

let shared = null;
let stoppedOnce = null;

function leftovers() {
  if (!shared) shared = createLeftovers(require('electron').app.getPath('userData'));
  return shared;
}

/**
 * Once a run, before the first Studio starts: stop those a crash left.
 * Resolves to how many were stopped (0 on later calls).
 */
function stopLeftoversOnce() {
  if (stoppedOnce) return Promise.resolve(0);
  stoppedOnce = Promise.resolve().then(() => {
    const stopped = leftovers().stop();
    if (stopped.length) console.log(`Stopped ${stopped.length} Studio(s) left running by an earlier run`);
    return stopped.length;
  });
  return stoppedOnce;
}

module.exports = { createLeftovers, isStudio, leftovers, stopLeftoversOnce };

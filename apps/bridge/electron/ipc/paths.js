const path = require('path');
const { app } = require('electron');

/** What the platform calls a program: `.exe` on Windows. */
const EXE = process.platform === 'win32' ? '.exe' : '';

/** A program this app bundles (or, in development, one cargo built). */
function getBinaryPath(name) {
  const devPath = path.join(__dirname, '..', '..', '..', '..', 'target', 'release', name + EXE);
  const prodPath = path.join(process.resourcesPath || '', 'bin', name + EXE);
  const isDev = !app.isPackaged;
  return isDev ? devPath : prodPath;
}

module.exports = { getBinaryPath, EXE };

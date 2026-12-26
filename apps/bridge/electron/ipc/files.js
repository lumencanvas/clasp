const { ipcMain, dialog, app } = require('electron');
const path = require('path');
const fs = require('fs');
const { state, getMainWindow } = require('./state');
const { setLearnMode } = require('./bridge-service');
const { startServer, stopServer } = require('./server-manager');
const { exportCommands } = require('./cli-export');
const { routeSignal } = require('./route-output');

const configPath = path.join(app.getPath('userData'), 'clasp-config.json');

const { createFileGrants } = require('./file-grants');

// Files the user picked in this session's dialogs; nothing else.
const fileGrants = createFileGrants();

function registerFileHandlers() {
  ipcMain.handle('get-devices', async () => state.devices);

  // The setup as commands; secrets are replaced (see cli-export.js).
  ipcMain.handle('export-commands', (event, setup) => exportCommands(setup));

  ipcMain.handle('add-server', async (event, address) => {
    const server = {
      id: Date.now().toString(),
      name: `Server @ ${address}`,
      address,
      protocol: 'clasp',
      status: 'available',
    };
    state.devices.push(server);
    getMainWindow()?.webContents.send('device-found', server);
    return server;
  });

  ipcMain.handle('start-server', async (event, config) => {
    try {
      return await startServer(config);
    } catch (err) {
      console.error('Failed to start server:', err);
      const serverId = config.id || Date.now().toString();
      getMainWindow()?.webContents.send('server-status', {
        id: serverId,
        status: 'error',
        error: err.message,
      });
      throw err;
    }
  });

  ipcMain.handle('stop-server', async (event, id) => {
    try {
      const stopped = await stopServer(id);
      const idx = state.devices.findIndex(d => d.id === id);
      if (idx !== -1) state.devices.splice(idx, 1);
      getMainWindow()?.webContents.send('server-status', {
        id,
        status: 'stopped',
      });
      return stopped;
    } catch (err) {
      console.error('Failed to stop server:', err);
      throw err;
    }
  });

  // What a Studio runs on, and its auth port when it asks for a code.
  ipcMain.handle('studio-engine', (event, id) => {
    const { runningServers } = require('./state');
    const { studioEngine } = require('./studio-engine');
    const server = id ? runningServers.get(id) : null;
    return {
      engine: server?.engine ?? studioEngine(),
      authPort: server?.authPort ?? null,
      consoleSetup: server?.consoleSetup ?? null,
    };
  });

  ipcMain.handle('get-server-logs', async (event, id) => {
    const { runningServers } = require('./state');
    const server = runningServers.get(id);
    return server ? server.logs : [];
  });

  // A signal route's output (see route-output.js).
  ipcMain.handle('route-signal', (event, signal) => routeSignal(signal));

  // Learn mode
  ipcMain.handle('start-learn-mode', async (event, target) => {
    setLearnMode(true, target);
    return true;
  });

  ipcMain.handle('stop-learn-mode', async () => {
    setLearnMode(false);
    return true;
  });

  // Configuration
  ipcMain.handle('get-app-version', () => app.getVersion());

  ipcMain.handle('is-first-run', () => {
    try {
      if (!fs.existsSync(configPath)) return true;
      const config = JSON.parse(fs.readFileSync(configPath, 'utf8'));
      return !config.firstRunComplete;
    } catch (e) {
      return true;
    }
  });

  ipcMain.handle('set-first-run-complete', () => {
    try {
      let config = {};
      if (fs.existsSync(configPath)) {
        config = JSON.parse(fs.readFileSync(configPath, 'utf8'));
      }
      config.firstRunComplete = true;
      config.firstRunDate = new Date().toISOString();
      fs.writeFileSync(configPath, JSON.stringify(config, null, 2));
      return true;
    } catch (e) {
      console.error('Failed to save first run state:', e);
      return false;
    }
  });

  // File dialogs
  ipcMain.handle('show-save-dialog', async (event, options) => {
    const mainWindow = getMainWindow();
    const result = await dialog.showSaveDialog(mainWindow, {
      title: options.title || 'Save Configuration',
      defaultPath: options.defaultPath || 'clasp-config.json',
      filters: options.filters || [
        { name: 'JSON Files', extensions: ['json'] },
        { name: 'All Files', extensions: ['*'] },
      ],
    });
    if (!result.canceled) fileGrants.grantWrite(result.filePath);
    return result;
  });

  ipcMain.handle('show-open-dialog', async (event, options) => {
    const mainWindow = getMainWindow();
    const result = await dialog.showOpenDialog(mainWindow, {
      title: options.title || 'Load Configuration',
      filters: options.filters || [
        { name: 'JSON Files', extensions: ['json'] },
        { name: 'All Files', extensions: ['*'] },
      ],
      properties: ['openFile'],
    });
    if (!result.canceled) fileGrants.grantRead(result.filePaths);
    return result;
  });

  ipcMain.handle('write-file', async (event, { path: filePath, content }) => {
    try {
      if (!fileGrants.canWrite(filePath)) {
        return { success: false, error: 'Access denied: choose the file in a save dialog first' };
      }
      fs.writeFileSync(filePath, content, 'utf8');
      return { success: true };
    } catch (e) {
      return { success: false, error: e.message };
    }
  });

  ipcMain.handle('read-file', async (event, filePath) => {
    try {
      if (!fileGrants.canRead(filePath)) {
        return { success: false, error: 'Access denied: choose the file in an open dialog first' };
      }
      const content = fs.readFileSync(filePath, 'utf8');
      return { success: true, content };
    } catch (e) {
      return { success: false, error: e.message };
    }
  });
}

module.exports = { registerFileHandlers };

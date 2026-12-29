const { app, BrowserWindow, shell, protocol, net, nativeTheme, ipcMain, Notification } = require('electron');
const path = require('path');
const { setMainWindow, claspMonitors } = require('./ipc/state');
const { initPersistentLogging } = require('./ipc/logging');
const { startBridgeService, stopBridgeService } = require('./ipc/bridge-service');
const { stopAllServers } = require('./ipc/server-manager');
const { registerFileHandlers } = require('./ipc/files');
const { registerHardwareHandlers } = require('./ipc/hardware');
const { registerDiagnosticsHandlers, startStatsBroadcast, stopStatsBroadcast } = require('./ipc/diagnostics');
const { registerDefraHandlers } = require('./ipc/defra');
const { registerBrowseHandler } = require('./ipc/browse');
const { guardWebContents } = require('./navigation');
const { START_URL, BLANK_URL, registerAppScheme, serveApp } = require('./app-protocol');
const { moveFileStorage } = require('./storage-move');
const { createTray } = require('./tray');
const { createAppSettings } = require('./app-settings');
const { getBridgeService } = require('./ipc/state');

// One Bridge per profile. A second would take this one's Studio for one a
// crash left and stop it, and fight it for the Studio's port: it shows
// this window instead, and exits before starting anything.
const primary = app.requestSingleInstanceLock();
if (!primary) app.exit(0);
app.on('second-instance', () => showWindow());

// Before ready: the packaged page loads from app:// (see app-protocol.js).
registerAppScheme(protocol);

let mainWindow;
let settings;
// Set once the user quits; until then closing the window only hides it
// (when the app keeps running), so cables and devices carry on.
let quitting = false;
let toldAboutTray = false;

/** Bring the window back, making it again if it was closed. */
function showWindow() {
  if (!getBridgeService()) startBridgeService();
  if (mainWindow) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  } else {
    createWindow();
  }
}

async function createWindow() {
  mainWindow = new BrowserWindow({
    width: 1152,
    height: 810,
    minWidth: 900,
    minHeight: 600,
    webPreferences: {
      nodeIntegration: false,
      contextIsolation: true,
      sandbox: true,
      webviewTag: false,
      preload: path.join(__dirname, 'preload.js'),
      // Cables run in the page: shaping, rate caps and the test signals
      // keep time while the window is hidden behind a show's other apps.
      backgroundThrottling: false,
    },
    titleBarStyle: 'hiddenInset',
    // The PEGBOARD paper of the skin the page will pick.
    backgroundColor: nativeTheme.shouldUseDarkColors ? '#191b1d' : '#f4ecdc',
    show: false,
  });

  setMainWindow(mainWindow);

  const isDev = !app.isPackaged;

  if (isDev) {
    mainWindow.loadURL('http://localhost:5173').catch(() => {
      mainWindow.loadFile(path.join(__dirname, '../dist/index.html')).catch(() => {
        console.error('Failed to load app - neither Vite dev server nor dist/index.html available');
      });
    });
    mainWindow.webContents.openDevTools();
  } else {
    // Settings saved while the page loaded from file:// (4.x). The main
    // window exists first, so closing the helper window does not count as
    // the last window closing.
    try {
      const copied = await moveFileStorage({
        BrowserWindow,
        userData: app.getPath('userData'),
        blankUrl: BLANK_URL,
      });
      if (copied) console.log(`Moved ${copied} saved settings to the app origin`);
    } catch (e) {
      console.error('Could not move saved settings to the app origin:', e);
    }
    mainWindow.loadURL(START_URL);
  }

  mainWindow.once('ready-to-show', () => {
    mainWindow.show();
    startStatsBroadcast();
  });

  mainWindow.on('close', (event) => {
    if (quitting || !settings?.get().keepRunning) return;
    event.preventDefault();
    mainWindow.hide();
    if (process.platform !== 'darwin' && !toldAboutTray && Notification.isSupported()) {
      toldAboutTray = true;
      new Notification({
        title: 'CLASP Bridge is still running',
        body: 'Cables and devices keep going. Quit from its icon in the tray.',
      }).show();
    }
  });

  mainWindow.on('closed', () => {
    mainWindow = null;
    setMainWindow(null);
    stopStatsBroadcast();
  });
}

// Every window and frame stays on the app's own page.
app.on('web-contents-created', (_event, contents) => {
  guardWebContents(contents, (url) => shell.openExternal(url));
});

// Register all IPC handlers
registerFileHandlers();
registerHardwareHandlers();
registerDiagnosticsHandlers();
registerDefraHandlers(ipcMain);
registerBrowseHandler();

app.whenReady().then(() => {
  if (!primary) return;
  console.log('App ready, initializing...');
  initPersistentLogging();
  console.log('Starting bridge service...');
  startBridgeService();
  serveApp(protocol, net, path.join(__dirname, '../dist'));
  settings = createAppSettings(app);
  ipcMain.handle('app-settings-get', () => settings.get());
  ipcMain.handle('app-settings-set', (_event, patch) => settings.set(patch && typeof patch === 'object' ? patch : {}));
  try {
    createTray({ show: showWindow, settings });
  } catch (e) {
    console.error('No tray icon:', e);
  }
  console.log('Creating window...');
  createWindow();
});

// Reached only when the app does not keep running: then closing the window
// quits, on every platform, so nothing runs unseen.
app.on('window-all-closed', () => {
  app.quit();
});

app.on('activate', showWindow);


// A kill (or Ctrl+C in a terminal) quits the way the menu does, so the
// Studio and the bridge service stop with the app.
for (const signal of ['SIGTERM', 'SIGINT']) process.on(signal, () => app.quit());

// Everything stops here: app.exit below skips will-quit. Once only, as
// app.exit is reached while a second quit waits.
let stopping = null;
app.on('before-quit', async (event) => {
  quitting = true;
  event.preventDefault();
  if (stopping) return;
  stopping = (async () => {
    stopStatsBroadcast();
    for (const [, ws] of claspMonitors) {
      try { ws.close(); } catch (e) { /* ignore */ }
    }
    claspMonitors.clear();
    try {
      // A Studio has 5 seconds to write its state (server-manager.js).
      await Promise.race([
        stopAllServers(),
        new Promise(resolve => setTimeout(resolve, 6000)),
      ]);
    } catch (e) { /* ignore cleanup errors */ }
    await stopBridgeService();
    app.exit(0);
  })();
});

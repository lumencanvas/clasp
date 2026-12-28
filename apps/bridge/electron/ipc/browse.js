// Looking through an industrial device for points, for the device form's
// Browse. The service connects with the settings the form has now, through
// the same spec a bridge would start with, so a wrong address or slot
// shows here before anything is saved.

const { ipcMain } = require('electron');
const { bridgeSpec } = require('./bridge-spec');
const { browseOnService, sclPointsOnService } = require('./bridge-service');

/** The devices that can be looked through. */
const BROWSES = ['opcua', 'logix', 'ads', 'bacnet', 'mbus', 'canopen', 'iec61850'];

/** The browse request for `connection` (the form's values) at `at`. */
function browseRequest(connection, at) {
  const type = connection.type || connection.protocol;
  if (!BROWSES.includes(type)) throw new Error('Only an OPC UA server, a Logix controller, a TwinCAT PLC, a BACnet device, an M-Bus, a CANopen network or an IEC 61850 IED can be looked through');
  const { source, source_addr, config } = bridgeSpec(connection).request;
  return { protocol: source, addr: source_addr, options: config, at };
}

function registerBrowseHandler() {
  // Answers { success, data } or { success: false, error }, so the form
  // shows the device's own words.
  ipcMain.handle('browse-device', async (_event, { connection, at }) => {
    try {
      return { success: true, data: await browseOnService(browseRequest(connection, at)) };
    } catch (e) {
      return { success: false, error: e.message };
    }
  });
  // An IED's SCL file, read by the service into points.
  ipcMain.handle('scl-points', async (_event, { scl, ied }) => {
    try {
      const data = await sclPointsOnService({ scl: String(scl ?? ''), ied: ied ? String(ied) : null });
      return { success: true, points: data.points ?? [], options: data.options ?? {} };
    } catch (e) {
      return { success: false, error: e.message };
    }
  });
}

module.exports = { BROWSES, browseRequest, registerBrowseHandler };

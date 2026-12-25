// The Bridge in the menu bar or system tray: it keeps cables running with
// the window closed, and says so. Its icon is drawn here (two jacks and a
// cable), so no image file has to ship.
const { Tray, Menu, nativeImage, app } = require('electron');
const zlib = require('zlib');

/** A PNG of `size` px, from a function giving each pixel's alpha 0..1. */
function png(size, alphaAt, rgb) {
  const rows = [];
  for (let y = 0; y < size; y++) {
    const row = Buffer.alloc(1 + size * 4);
    for (let x = 0; x < size; x++) {
      const a = Math.max(0, Math.min(1, alphaAt(x + 0.5, y + 0.5)));
      row.set([rgb[0], rgb[1], rgb[2], Math.round(a * 255)], 1 + x * 4);
    }
    rows.push(row);
  }
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (buf) => {
    let c = 0xffffffff;
    for (const b of buf) c = crcTable[(c ^ b) & 255] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type), data]);
    const sum = Buffer.alloc(4);
    sum.writeUInt32BE(crc(body));
    return Buffer.concat([len, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(size, 0);
  head.writeUInt32BE(size, 4);
  head.set([8, 6, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', head),
    chunk('IDAT', zlib.deflateSync(Buffer.concat(rows))),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

/** Two jacks joined by a cable, in a box of side 1. */
function glyph(u, v) {
  const ring = (cx, cy) => {
    const d = Math.hypot(u - cx, v - cy);
    return Math.abs(d - 0.15) < 0.055 ? 1 : 0;
  };
  // The cable: a straight run between the jacks' edges.
  const ax = 0.3, ay = 0.7, bx = 0.7, by = 0.3;
  const t = Math.max(0, Math.min(1, ((u - ax) * (bx - ax) + (v - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2)));
  const dist = Math.hypot(u - (ax + t * (bx - ax)), v - (ay + t * (by - ay)));
  const cable = dist < 0.05 && Math.hypot(u - ax, v - ay) > 0.2 && Math.hypot(u - bx, v - by) > 0.2 ? 1 : 0;
  return Math.max(ring(0.2, 0.8), ring(0.8, 0.2), cable);
}

function icon() {
  const mac = process.platform === 'darwin';
  // Black and marked as a template on macOS, so the menu bar tints it;
  // teal elsewhere, which reads on light and dark taskbars.
  const rgb = mac ? [0, 0, 0] : [18, 160, 142];
  const image = nativeImage.createEmpty();
  for (const scale of [1, 2]) {
    const size = 16 * scale;
    // 4x4 samples per pixel for smooth edges.
    const alpha = (x, y) => {
      let sum = 0;
      for (let i = 0; i < 4; i++) for (let j = 0; j < 4; j++) {
        sum += glyph((x - 0.5 + (i + 0.5) / 4) / size, (y - 0.5 + (j + 0.5) / 4) / size);
      }
      return sum / 16;
    };
    image.addRepresentation({ scaleFactor: scale, width: size, height: size, buffer: png(size, alpha, rgb) });
  }
  if (mac) image.setTemplateImage(true);
  return image;
}

let tray = null;

/**
 * Show the tray icon. `opts.show` brings the window back, `opts.settings`
 * reads and writes the app settings.
 */
function createTray(opts) {
  if (tray) return tray;
  tray = new Tray(icon());
  tray.setToolTip('CLASP Bridge');
  const rebuild = () => {
    const s = opts.settings.get();
    const items = [
      { label: 'Show the Bridge', click: opts.show },
      { type: 'separator' },
      {
        label: 'Keep running when the window is closed',
        type: 'checkbox',
        checked: s.keepRunning,
        click: (item) => opts.settings.set({ keepRunning: item.checked }),
      },
    ];
    if (process.platform !== 'linux') {
      items.push({
        label: 'Open at login',
        type: 'checkbox',
        checked: s.openAtLogin,
        click: (item) => opts.settings.set({ openAtLogin: item.checked }),
      });
    }
    items.push({ type: 'separator' }, { label: 'Quit CLASP Bridge', click: () => app.quit() });
    tray.setContextMenu(Menu.buildFromTemplate(items));
  };
  rebuild();
  opts.settings.onChange(rebuild);
  // A click on Windows and Linux brings the window back; macOS opens the menu.
  if (process.platform !== 'darwin') tray.on('click', opts.show);
  return tray;
}

module.exports = { createTray, glyph, png };

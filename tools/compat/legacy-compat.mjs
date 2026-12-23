// Cross-version check of what an unchanged 3.x or 4.x app depends on:
// addresses without a leading slash, a repeat of current values after a
// reconnect, the timeline call shapes. Each check uses its own namespace.
// node legacy-compat.mjs <path to the client's index.mjs> <ws url> <label>
const [modPath, url, label] = process.argv.slice(2);
const { Clasp } = await import(modPath);
const run = `${label.replace(/[^a-z0-9]/gi, '')}${Date.now() % 100000}`;
const results = [];
const check = (name, ok, detail = '') => results.push({ name, ok: !!ok, detail: String(detail) });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const clients = [];
const connect = async (name) => {
  const c = new Clasp(url, { name, reconnectInterval: 300 });
  await c.connect();
  clients.push(c);
  return c;
};
const timed = (p, ms = 2500) =>
  Promise.race([p.then((v) => ({ v }), (e) => ({ e: e?.message || String(e) })), sleep(ms).then(() => ({ e: 'timeout' }))]);

async function scenario(name, fn) {
  try {
    await fn();
  } catch (e) {
    check(name, false, `threw: ${e?.message || e}`);
  }
}

const a = await connect('a');
const b = await connect('b');

await scenario('unslashed set, then get', async () => {
  const addr = `${run}-1/x`;
  a.set(addr, 41);
  await sleep(200);
  const r = await timed(a.get(addr));
  check('unslashed set, then get', r.v === 41, JSON.stringify(r));
});

await scenario('unslashed subscribe gets unslashed set', async () => {
  const seen = [];
  b.subscribe(`${run}-2/**`, (value, address) => seen.push([address, value]));
  await sleep(200);
  a.set(`${run}-2/y`, 5);
  await sleep(400);
  check('unslashed subscribe gets unslashed set', seen.some(([ad, v]) => ad === `${run}-2/y` && v === 5), JSON.stringify(seen));
});

await scenario('unslashed exact subscribe gets an event', async () => {
  const seen = [];
  b.subscribe(`${run}-3/e`, (value, address) => seen.push([address, value]));
  await sleep(200);
  a.emit(`${run}-3/e`, { k: 1 });
  await sleep(400);
  check('unslashed exact subscribe gets an event', seen.length === 1, JSON.stringify(seen));
});

await scenario('slashed subscriber gets an unslashed set', async () => {
  const seen = [];
  b.subscribe(`/${run}-4/**`, (value, address) => seen.push([address, value]));
  await sleep(200);
  a.set(`${run}-4/q`, 7);
  await sleep(400);
  check('slashed subscriber gets an unslashed set', seen.some(([ad, v]) => ad === `/${run}-4/q` && v === 7), JSON.stringify(seen));
});

await scenario('bare ** sees a slashed set', async () => {
  const c = await connect('c');
  const seen = [];
  c.subscribe('**', (value, address) => seen.push([address, value]));
  await sleep(300);
  a.set(`/${run}-5/z`, 9);
  await sleep(400);
  check('bare ** sees a slashed set', seen.some(([, v]) => v === 9), JSON.stringify(seen.filter(([ad]) => ad.includes(`${run}-5`))));
});

await scenario('unslashed get by another client', async () => {
  const addr = `${run}-6/x`;
  a.set(addr, 'v');
  await sleep(200);
  const c = await connect('c2');
  const r = await timed(c.get(addr));
  check('unslashed get by another client', r.v === 'v', JSON.stringify(r));
});

// A 4.x client repeats twice (the snapshots after WELCOME and after its
// SUBSCRIBE both call back), a 5.0 client once; either way a callback hears
// the current value again after the reconnect.
await scenario('current values repeat after a reconnect', async () => {
  const addr = `/${run}-7/v`;
  a.set(addr, 1);
  await sleep(200);
  const c = new Clasp(url, { name: 'r', reconnectInterval: 300 });
  clients.push(c);
  let count = 0;
  c.subscribe(`/${run}-7/**`, (value, address) => {
    if (address === addr) count++;
  });
  await c.connect();
  await sleep(500);
  const before = count;
  let reconnected = false;
  c.onConnect?.(() => {
    reconnected = true;
  });
  c.ws?.close();
  for (let i = 0; i < 40 && !reconnected; i++) await sleep(100);
  await sleep(600);
  check('current values repeat after a reconnect', reconnected && count > before, `before ${before}, after ${count}, reconnected ${reconnected}`);
});

await scenario('timeline with a config object does not throw', async () => {
  a.timeline(`/${run}-8/t`, { keyframes: [{ time: 0, value: 0 }, { time: 1000000, value: 1 }], loop: false, duration: 1000000 });
  check('timeline with a config object does not throw', true);
});

await scenario('timeline with a keyframe array', async () => {
  const seen = [];
  b.subscribe(`/${run}-9/**`, (value) => seen.push(value));
  await sleep(200);
  a.timeline(`/${run}-9/t`, [{ time: 0, value: 0 }, { time: 1000000, value: 1 }], { loop: true });
  await sleep(400);
  check('timeline with a keyframe array', seen.length === 1, JSON.stringify(seen));
});

for (const c of clients) {
  try {
    c.close();
  } catch {}
}
console.log(JSON.stringify({ label, url, results }));
process.exit(0);

// Cross-version check: one CLASP JS client build against one router.
// node js-compat.mjs <path to the client's index.mjs> <ws url> <label>
const [modPath, url, label] = process.argv.slice(2);
const { ClaspBuilder } = await import(modPath);
const ns = `/compat/${label}`;
const results = [];
const check = (name, ok, detail = '') => results.push({ name, ok: !!ok, detail });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const connect = (name) => new ClaspBuilder(url).withName(name).connect();

try {
  const a = await connect('a');
  const b = await connect('b');
  const seen = new Map();
  b.subscribe(`${ns}/**`, (value, address) => {
    if (!seen.has(address)) seen.set(address, []);
    seen.get(address).push(value);
  });
  await sleep(300);

  a.set(`${ns}/p`, 1);
  a.set(`${ns}/p`, 2);
  a.set(`${ns}/text`, 'hello');
  a.set(`${ns}/obj`, { r: 255, list: [1, 2.5, 'x'] });
  a.emit(`${ns}/e`, { k: 1 });
  a.stream(`${ns}/s`, 0.5);
  a.gesture(`${ns}/g`, 7, 'start', { x: 0 });
  a.gesture(`${ns}/g`, 7, 'move', { x: 1 });
  a.gesture(`${ns}/g`, 7, 'end', { x: 2 });
  a.bundle([{ set: [`${ns}/b1`, 1] }, { set: [`${ns}/b2`, 2] }, { emit: [`${ns}/be`, 3] }]);
  await sleep(1000);

  const last = (addr) => seen.get(`${ns}/${addr}`)?.at(-1);
  check('set delivered, last value wins', last('p') === 2, JSON.stringify(seen.get(`${ns}/p`)));
  check('string value', last('text') === 'hello');
  const sorted = (o) => JSON.stringify(o, Object.keys(o ?? {}).sort());
  check('map value', last('obj')?.r === 255 && JSON.stringify(last('obj')?.list) === JSON.stringify([1, 2.5, 'x']), sorted(last('obj')));
  check('event delivered', seen.has(`${ns}/e`), JSON.stringify(seen.get(`${ns}/e`)));
  check('stream delivered', seen.has(`${ns}/s`));
  check('gesture end delivered', seen.has(`${ns}/g`), JSON.stringify(seen.get(`${ns}/g`)));
  check('bundle sets delivered', last('b1') === 1 && last('b2') === 2);
  check('bundle event delivered', seen.has(`${ns}/be`));
  check('trailing ** does not match the parent', !seen.has(ns));

  check('get by the writer', (await a.get(`${ns}/p`)) === 2);
  const fresh = await connect('fresh');
  check('get by another client', (await fresh.get(`${ns}/text`)) === 'hello');

  const t0 = Date.now();
  let missing;
  try {
    missing = await Promise.race([fresh.get(`${ns}/missing`), sleep(8000).then(() => 'hung')]);
  } catch (e) {
    missing = `rejected: ${e.message}`;
  }
  check('get of a missing address ends', missing !== 'hung', `${missing} after ${Date.now() - t0} ms`);

  const late = await connect('late');
  const lateSeen = new Map();
  late.subscribe(`${ns}/**`, (value, address) => lateSeen.set(address, value));
  await sleep(700);
  check('late joiner gets current values', lateSeen.get(`${ns}/p`) === 2 && lateSeen.get(`${ns}/b2`) === 2, JSON.stringify([...lateSeen]));
  check('late joiner gets no events', !lateSeen.has(`${ns}/e`));

  let refused = null;
  a.onError?.((e) => { refused = e?.message || String(e); });
  a.set('no/slash', 1);
  await sleep(300);
  check('address without a leading slash is refused (info)', true, refused || 'no error reported');

  for (const c of [a, b, fresh, late]) c.close();
} catch (e) {
  check('run', false, e.stack || String(e));
}
console.log(JSON.stringify({ label, url, results }));
process.exit(0);

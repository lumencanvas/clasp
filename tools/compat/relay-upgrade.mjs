// The params half of relay-upgrade.sh: one param of each value type.
// node relay-upgrade.mjs <path to the client's index.mjs> <write|read> <ws url> <token>
// write sets them; read checks they are all back, and exits 1 if not.
const [modPath, mode, url, token] = process.argv.slice(2);
const { Clasp } = await import(modPath);

const params = {
  '/upgrade/int': 7,
  '/upgrade/float': 1.5,
  '/upgrade/string': 'kept',
  '/upgrade/bool': true,
  '/upgrade/list': [1, 'two', 3.5],
  '/upgrade/map': { a: 1, nested: { b: [true, null] } },
  '/upgrade/bytes': new Uint8Array([0, 1, 254, 255]),
};
// Maps are unordered: compare them with their keys sorted.
const canon = (v) =>
  v instanceof Uint8Array ? Array.from(v)
  : Array.isArray(v) ? v.map(canon)
  : v && typeof v === 'object' ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, canon(v[k])]))
  : v;
const show = (v) => JSON.stringify(canon(v));

const client = await Clasp.builder(url).withToken(token).withReconnect(false).connect();
let failures = 0;
if (mode === 'write') {
  for (const [address, value] of Object.entries(params)) client.set(address, value);
  // A GET after the SETs returns once the router has applied them.
  await client.get('/upgrade/bytes');
} else {
  for (const [address, value] of Object.entries(params)) {
    const got = await client.get(address).catch((e) => `ERROR ${e.message}`);
    const ok = show(got) === show(value);
    if (!ok) failures++;
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${address} ${show(got)}`);
  }
}
client.close();
process.exit(failures ? 1 : 0);

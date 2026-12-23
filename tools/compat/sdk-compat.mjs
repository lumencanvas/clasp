// The published @clasp-to/sdk 4.5.0 with whichever @clasp-to/core npm put
// next to it (`^4.1.0`, so 4.4.0 once it is released), and two
// @clasp-to/crypto 4.3.0 peers (wire v1) through the relay.
// node sdk-compat.mjs <node_modules dir> <ws url> <label>
const [modules, url, label] = process.argv.slice(2);
const { default: clasp } = await import(`${modules}/@clasp-to/sdk/dist/index.mjs`);
const { Clasp } = await import(`${modules}/@clasp-to/core/dist/index.mjs`);
const { CryptoClient, MemoryKeyStore } = await import(`${modules}/@clasp-to/crypto/dist/index.mjs`);
const results = [];
const check = (name, ok, detail = '') => results.push({ name, ok: !!ok, detail: String(detail) });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const run = `/sdk${label.replace(/[^a-z0-9]/gi, '')}${Date.now() % 100000}`;

try {
  const a = await clasp(url, { name: 'sdk a' });
  const b = await clasp(url, { name: 'sdk b' });
  await a.set(`${run}/value`, 0.8);
  check('sdk set then get', (await a.get(`${run}/value`)) === 0.8);
  check('sdk get by another client', (await b.get(`${run}/value`)) === 0.8);

  const seen = [];
  b.on(`${run}/live/**`, (v, address) => seen.push(address));
  await sleep(200);
  await a.set(`${run}/live/x`, 1);
  await a.emit(`${run}/live/go`, { scene: 2 });
  a.stream(`${run}/live/accel`, { x: 0.1 });
  a.bundle([{ set: [`${run}/live/y`, 2] }, { emit: [`${run}/live/cue`, 'go'] }]);
  await sleep(500);
  for (const what of ['x', 'go', 'accel', 'y', 'cue']) {
    check(`sdk subscriber gets ${what}`, seen.includes(`${run}/live/${what}`), seen.join(' '));
  }
  a.close?.();
  b.close?.();
} catch (e) {
  check('sdk calls', false, e.message);
}

try {
  const ns = `${run}/e2e`;
  const peer = async (id) => {
    const client = await Clasp.builder(url).withName(id).connect();
    const crypto = new CryptoClient(client, { identityId: id, store: new MemoryKeyStore() });
    const session = crypto.session(ns);
    await session.start();
    return { client, crypto, session };
  };
  const alice = await peer('alice');
  await alice.session.enableEncryption();
  const bob = await peer('bob');
  await bob.session.requestGroupKey();
  const got = [];
  bob.crypto.subscribe(`${ns}/**`, (value) => got.push(value));
  let decrypted = false;
  for (let i = 0; i < 20 && !decrypted; i++) {
    await sleep(250);
    await alice.crypto.set(`${ns}/fader`, i);
    decrypted = got.some((v) => typeof v === 'number');
  }
  check('crypto 4.3.0 peers decrypt (wire v1)', decrypted, JSON.stringify(got.slice(0, 1)));
  alice.client.close();
  bob.client.close();
} catch (e) {
  check('crypto 4.3.0 peers decrypt (wire v1)', false, e.message);
}

console.log(JSON.stringify({ label, results }));
process.exit(0);

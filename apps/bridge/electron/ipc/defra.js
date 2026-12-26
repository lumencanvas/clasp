// DefraDB: a node's status, and snapshots of the whole setup (the patch
// without secrets, the rules, the access settings) kept in it. Nodes that
// are peered sync their documents, so a team sees each other's snapshots.
//
// The calls are the ones clasp-config-defra makes (CI runs it against a
// real node): GraphQL on /api/v0/graphql, schemas on /api/v0/collections.
// Snapshots have a collection of their own, ClaspBridgePatch, so tools
// reading the crate's typed ClaspConfigSnapshot are not handed a patch.

const PATCH_SDL = `type ClaspBridgePatch {
    patchId: String @index
    name: String
    note: String
    patch: String
    rules: String
    access: String
    owner: String @index
    createdAt: Int
}`;

const LIST_FIELDS = '_docID patchId name note owner createdAt';

/** A GraphQL string literal: JSON's escapes are a subset of GraphQL's. */
function gqlString(value) {
  return JSON.stringify(String(value ?? ''));
}

/** The node's base address, or an error naming what is wrong with it. */
function baseUrl(url) {
  let u;
  try {
    u = new URL(String(url || '').trim());
  } catch {
    throw new Error('Give the node as an address such as http://localhost:9181');
  }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') throw new Error('A DefraDB node is reached over http or https');
  return u.origin + u.pathname.replace(/\/+$/, '');
}

function saveMutation(s) {
  return `mutation { add_ClaspBridgePatch(input: {
    patchId: ${gqlString(s.patchId)}, name: ${gqlString(s.name)}, note: ${gqlString(s.note)},
    patch: ${gqlString(s.patch)}, rules: ${gqlString(s.rules)}, access: ${gqlString(s.access)},
    owner: ${gqlString(s.owner)}, createdAt: ${Math.floor(Number(s.createdAt) || Date.now() / 1000)}
  }) { _docID } }`;
}

function listQuery() {
  return `{ ClaspBridgePatch(order: {createdAt: DESC}) { ${LIST_FIELDS} } }`;
}

function getQuery(patchId) {
  return `{ ClaspBridgePatch(filter: {patchId: {_eq: ${gqlString(patchId)}}}) { ${LIST_FIELDS} patch rules access } }`;
}

/** How long a node has to answer before it counts as down. */
const TIMEOUT_MS = 8000;

/** `fetchImpl` is the global fetch, or a stand-in in tests. */
function client(url, fetchImpl = fetch) {
  const base = baseUrl(url);
  const send = async (path, init) => {
    try {
      return await fetchImpl(`${base}${path}`, { ...init, signal: AbortSignal.timeout(TIMEOUT_MS) });
    } catch (e) {
      if (e?.name === 'TimeoutError' || e?.name === 'AbortError') throw new Error(`No answer from ${base} in ${TIMEOUT_MS / 1000} seconds`);
      throw new Error(`Nothing answers at ${base}: check the address, and that the node is running`);
    }
  };
  async function graphql(query) {
    const resp = await send('/api/v0/graphql', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ query }),
    });
    if (!resp.ok) throw new Error(`The node answered ${resp.status}`);
    const body = await resp.json();
    if (body.errors?.length) throw new Error(body.errors.map((e) => e.message).join('; '));
    return body.data ?? {};
  }
  async function provision() {
    const resp = await send('/api/v0/collections', {
      method: 'POST',
      headers: { 'Content-Type': 'text/plain' },
      body: PATCH_SDL,
    });
    if (resp.ok) return;
    const text = await resp.text().catch(() => '');
    // Already there from an earlier save, here or on a peer.
    if (!text.includes('already exists')) throw new Error(`The node refused the snapshot collection: ${text || resp.status}`);
  }
  return {
    async status() {
      try {
        // DefraDB 1.2 answers `{ __typename }` with "collection not found",
        // even with collections; the schema's query type is always there.
        await graphql('{ __schema { queryType { name } } }');
        return { ok: true };
      } catch (e) {
        return { ok: false, error: e.message };
      }
    },
    async save(snapshot) {
      await provision();
      const data = await graphql(saveMutation(snapshot));
      return { docId: data.add_ClaspBridgePatch?.[0]?._docID ?? data.add_ClaspBridgePatch?._docID ?? null };
    },
    async list() {
      await provision();
      return (await graphql(listQuery())).ClaspBridgePatch ?? [];
    },
    async get(patchId) {
      const found = (await graphql(getQuery(patchId))).ClaspBridgePatch ?? [];
      if (!found.length) throw new Error('That snapshot is not on the node any more');
      return found[0];
    },
  };
}

function registerDefraHandlers(ipcMain) {
  const wrap = (fn) => async (event, ...args) => {
    try {
      return { success: true, ...(await fn(...args)) };
    } catch (e) {
      return { success: false, error: e.message };
    }
  };
  ipcMain.handle('defra-status', wrap(async (url) => client(url).status()));
  ipcMain.handle('defra-save-patch', wrap(async (url, snapshot) => client(url).save(snapshot)));
  ipcMain.handle('defra-list-patches', wrap(async (url) => ({ patches: await client(url).list() })));
  ipcMain.handle('defra-get-patch', wrap(async (url, patchId) => ({ patch: await client(url).get(patchId) })));
}

module.exports = { registerDefraHandlers, client, baseUrl, gqlString, saveMutation, PATCH_SDL };

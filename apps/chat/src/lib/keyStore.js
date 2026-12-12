import { IndexedDBKeyStore } from '@clasp-to/crypto'

let store = null

/** The E2E key store (identity key, group keys, TOFU pins) in IndexedDB. */
export function keyStore() {
  if (!store) store = new IndexedDBKeyStore('chat')
  return store
}

/** Delete every E2E key this browser holds (identity, group keys, pins). */
export function deleteKeyStore() {
  store = null
  return new Promise((resolve) => {
    const request = indexedDB.deleteDatabase('clasp-crypto-chat')
    request.onsuccess = request.onerror = request.onblocked = () => resolve()
  })
}

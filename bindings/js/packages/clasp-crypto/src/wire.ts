/**
 * Wire format v2 of the E2E protocol: what is signed, what is
 * authenticated, and how a password gate proves knowledge of the password.
 * The Rust implementation (clasp-crypto, `wire.rs`) builds the same bytes;
 * the shared vectors in `crates/clasp-crypto/tests/vectors/e2e-v2.json`
 * check both.
 *
 * Every signed or authenticated input is the UTF-8 of a JSON array whose
 * first element is TAG and second the message kind, so inputs of different
 * kinds never collide and field boundaries are unambiguous.
 */

import { toBase64, fromBase64 } from './primitives'

/** Version of envelopes and key exchange messages this module builds. */
export const WIRE_VERSION = 2

/** First element of every signed or authenticated input. */
export const TAG = 'clasp-e2e-v2'

const PROOF_INFO = 'clasp-e2e-v2-proof'

const encoder = new TextEncoder()

// TS 5.9+ workaround, as in primitives.ts.
function buf(data: Uint8Array): ArrayBuffer {
  return data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) as ArrayBuffer
}

function input(fields: (string | number)[]): Uint8Array {
  return encoder.encode(JSON.stringify(fields))
}

/**
 * What a public key announcement signs. `proof` is undefined when
 * computing the password proof itself, and the proof (or '') when signing.
 */
export function announceInput(
  basePath: string,
  peerId: string,
  timestamp: number,
  ecdhFingerprint: string,
  proof?: string
): Uint8Array {
  const fields: (string | number)[] = [TAG, 'announce', basePath, peerId, timestamp, ecdhFingerprint]
  if (proof !== undefined) fields.push(proof)
  return input(fields)
}

/** What a key exchange message signs. */
export function keyexInput(
  basePath: string,
  fromId: string,
  toId: string,
  timestamp: number,
  ecdhFingerprint: string,
  ivB64: string,
  encryptedKeyB64: string
): Uint8Array {
  return input([TAG, 'keyex', basePath, fromId, toId, timestamp, ecdhFingerprint, ivB64, encryptedKeyB64])
}

/** Additional authenticated data of an envelope: its address and sender. */
export function envelopeAad(address: string, from: string): Uint8Array {
  return input([TAG, 'envelope', address, from])
}

/** Additional authenticated data of a group key sealed for one peer. */
export function keyexAad(basePath: string, fromId: string, toId: string): Uint8Array {
  return input([TAG, 'sealed-key', basePath, fromId, toId])
}

/** AES-256-GCM with additional authenticated data. */
export async function encryptAad(
  key: CryptoKey,
  plaintext: Uint8Array,
  aad: Uint8Array,
  iv: Uint8Array = crypto.getRandomValues(new Uint8Array(12))
): Promise<{ ciphertext: Uint8Array; iv: Uint8Array }> {
  const encrypted = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv: buf(iv), additionalData: buf(aad) } as AesGcmParams,
    key,
    buf(plaintext)
  )
  return { ciphertext: new Uint8Array(encrypted), iv }
}

/** Decrypt AES-256-GCM with additional authenticated data. */
export async function decryptAad(
  key: CryptoKey,
  ciphertext: Uint8Array,
  iv: Uint8Array,
  aad: Uint8Array
): Promise<Uint8Array> {
  const decrypted = await crypto.subtle.decrypt(
    { name: 'AES-GCM', iv: buf(iv), additionalData: buf(aad) } as AesGcmParams,
    key,
    buf(ciphertext)
  )
  return new Uint8Array(decrypted)
}

/**
 * Password proof over an announcement: HMAC-SHA256 keyed by
 * HKDF-SHA256(password hash, info `clasp-e2e-v2-proof`) over the
 * announcement's signing input without the proof, base64. It changes with
 * every announcement, so a copied proof does not pass for a later one, and
 * the password hash is never sent.
 */
export async function passwordProof(passwordHash: string, announceInputWithoutProof: Uint8Array): Promise<string> {
  const ikm = await crypto.subtle.importKey('raw', buf(encoder.encode(passwordHash)), 'HKDF', false, ['deriveKey'])
  const macKey = await crypto.subtle.deriveKey(
    {
      name: 'HKDF',
      hash: 'SHA-256',
      salt: buf(new Uint8Array(32)),
      info: buf(encoder.encode(PROOF_INFO)),
    } as HkdfParams,
    ikm,
    { name: 'HMAC', hash: 'SHA-256', length: 256 },
    false,
    ['sign']
  )
  const mac = await crypto.subtle.sign('HMAC', macKey, buf(announceInputWithoutProof))
  return toBase64(new Uint8Array(mac))
}

/**
 * Generate an identity (ECDSA P-256) key pair. The private key is
 * extractable so the key store can keep it across restarts; TOFU pins the
 * public key, so a new key on every start would read as a key change.
 */
export async function generateIdentityKeyPair(): Promise<{ publicKey: CryptoKey; privateKey: CryptoKey }> {
  const pair = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify'])
  return { publicKey: pair.publicKey, privateKey: pair.privateKey }
}

/** Import an identity private key from JWK (with `d`). */
export async function importIdentityPrivateKey(jwk: JsonWebKey): Promise<CryptoKey> {
  return crypto.subtle.importKey('jwk', jwk, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign'])
}

/** The public half of an identity JWK. */
export function publicJwk(jwk: JsonWebKey): JsonWebKey {
  return { crv: jwk.crv, ext: true, key_ops: ['verify'], kty: jwk.kty, x: jwk.x, y: jwk.y }
}

/** Sign `data` with an identity key; base64 of the 64-byte r||s signature. */
export async function signB64(privateKey: CryptoKey, data: Uint8Array): Promise<string> {
  const sig = await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, privateKey, buf(data))
  return toBase64(new Uint8Array(sig))
}

/** Verify a base64 identity signature over `data`. */
export async function verifyB64(publicJwkValue: JsonWebKey, data: Uint8Array, signatureB64: string): Promise<boolean> {
  try {
    const key = await crypto.subtle.importKey(
      'jwk',
      publicJwk(publicJwkValue),
      { name: 'ECDSA', namedCurve: 'P-256' },
      true,
      ['verify']
    )
    return await crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, key, buf(fromBase64(signatureB64)), buf(data))
  } catch {
    return false
  }
}

/**
 * Building and checking signed announcements and key exchange messages
 * (wire v2). Mirrors `signed.rs` in the Rust crate. Pure functions over
 * keys; the session decides what to trust.
 */

import type { KeyStore } from './types'
import {
  deriveSharedKey,
  exportKey,
  importGroupKey,
  importECDHPublicKey,
  fingerprint,
  constantTimeEqual,
  toBase64,
  fromBase64,
} from './primitives'
import {
  WIRE_VERSION,
  announceInput,
  keyexInput,
  keyexAad,
  encryptAad,
  decryptAad,
  passwordProof,
  generateIdentityKeyPair,
  importIdentityPrivateKey,
  publicJwk,
  signB64,
  verifyB64,
} from './wire'

/** A signed announcement of an ECDH public key, at `{base}/_e2e/pubkey/{peerId}`. */
export interface PublicKeyAnnouncement {
  v: number
  publicKey: JsonWebKey
  identityKey: JsonWebKey
  timestamp: number
  proof?: string
  sig: string
}

/** The group key sealed for one peer, signed by the sender's identity key. */
export interface KeyExchangeMessage {
  v: number
  fromId: string
  toId: string
  timestamp: number
  senderPublicKey: JsonWebKey
  identityKey: JsonWebKey
  encryptedKey: string
  iv: string
  sig: string
  proof?: string
}

/** An identity's long-lived signing key. */
export interface Identity {
  privateKey: CryptoKey
  publicJwk: JsonWebKey
}

/** Reserved store id of an identity's signing key (same as the Rust crate). */
export function identityKeyId(identityId: string): string {
  return `\0identity:${identityId}`
}

/** Load this identity's signing key from the store, or create and save one. */
export async function loadOrCreateIdentity(store: KeyStore, identityId: string): Promise<Identity> {
  const stored = await store.loadGroupKey(identityKeyId(identityId))
  if (stored?.key?.d) {
    return { privateKey: await importIdentityPrivateKey(stored.key), publicJwk: publicJwk(stored.key) }
  }
  const pair = await generateIdentityKeyPair()
  const jwk = await exportKey(pair.privateKey)
  await store.saveGroupKey(identityKeyId(identityId), { key: jwk, storedAt: Date.now() })
  return { privateKey: pair.privateKey, publicJwk: publicJwk(jwk) }
}

function isJwk(x: unknown): x is JsonWebKey {
  return typeof x === 'object' && x !== null && typeof (x as JsonWebKey).x === 'string'
}

function parse(data: unknown): Record<string, unknown> | null {
  if (typeof data === 'string') {
    try {
      data = JSON.parse(data)
    } catch {
      return null
    }
  }
  return typeof data === 'object' && data !== null ? (data as Record<string, unknown>) : null
}

/** The announcement in a received value, if it has the v2 shape. */
export function asAnnouncement(data: unknown): PublicKeyAnnouncement | null {
  const m = parse(data)
  if (!m) return null
  if (m.v !== WIRE_VERSION || typeof m.timestamp !== 'number' || typeof m.sig !== 'string') return null
  if (!isJwk(m.publicKey) || !isJwk(m.identityKey)) return null
  if (m.proof !== undefined && typeof m.proof !== 'string') return null
  return m as unknown as PublicKeyAnnouncement
}

/** The key exchange message in a received value, if it has the v2 shape. */
export function asKeyExchange(data: unknown): KeyExchangeMessage | null {
  const m = parse(data)
  if (!m) return null
  if (m.v !== WIRE_VERSION || typeof m.timestamp !== 'number') return null
  for (const f of ['fromId', 'toId', 'encryptedKey', 'iv', 'sig']) {
    if (typeof m[f] !== 'string') return null
  }
  if (!isJwk(m.senderPublicKey) || !isJwk(m.identityKey)) return null
  if (m.proof !== undefined && typeof m.proof !== 'string') return null
  return m as unknown as KeyExchangeMessage
}

async function proofMatches(passwordHash: string | undefined, input: Uint8Array, proof: string | undefined): Promise<boolean> {
  if (!passwordHash) return true
  if (proof === undefined) return false
  return constantTimeEqual(proof, await passwordProof(passwordHash, input))
}

/** A signed announcement of `ecdhPublicJwk` by `peerId`. */
export async function announcement(
  basePath: string,
  peerId: string,
  identity: Identity,
  ecdhPublicJwk: JsonWebKey,
  timestamp: number,
  passwordHash?: string
): Promise<PublicKeyAnnouncement> {
  const fp = await fingerprint(ecdhPublicJwk)
  const proof = passwordHash
    ? await passwordProof(passwordHash, announceInput(basePath, peerId, timestamp, fp))
    : undefined
  const sig = await signB64(identity.privateKey, announceInput(basePath, peerId, timestamp, fp, proof ?? ''))
  const ann: PublicKeyAnnouncement = {
    v: WIRE_VERSION,
    publicKey: ecdhPublicJwk,
    identityKey: identity.publicJwk,
    timestamp,
    sig,
  }
  if (proof !== undefined) ann.proof = proof
  return ann
}

/**
 * Whether an announcement's signature and (password-gated sessions)
 * password proof hold. Says nothing about the pinned identity key.
 */
export async function checkAnnouncement(
  basePath: string,
  peerId: string,
  ann: PublicKeyAnnouncement,
  passwordHash?: string
): Promise<boolean> {
  const fp = await fingerprint(ann.publicKey)
  const signed = announceInput(basePath, peerId, ann.timestamp, fp, ann.proof ?? '')
  if (!(await verifyB64(ann.identityKey, signed, ann.sig))) return false
  return proofMatches(passwordHash, announceInput(basePath, peerId, ann.timestamp, fp), ann.proof)
}

async function keyexSigningInput(basePath: string, m: KeyExchangeMessage): Promise<Uint8Array> {
  const fp = await fingerprint(m.senderPublicKey)
  return keyexInput(basePath, m.fromId, m.toId, m.timestamp, fp, m.iv, m.encryptedKey)
}

/** Seal `groupKey` for `toId` and sign the result. */
export async function seal(args: {
  basePath: string
  fromId: string
  toId: string
  identity: Identity
  ecdh: { publicKey: CryptoKey; privateKey: CryptoKey }
  peerEcdhPublic: JsonWebKey
  groupKey: CryptoKey
  timestamp: number
  passwordHash?: string
}): Promise<KeyExchangeMessage> {
  const shared = await deriveSharedKey(args.ecdh.privateKey, await importECDHPublicKey(args.peerEcdhPublic))
  const plaintext = new TextEncoder().encode(JSON.stringify(await exportKey(args.groupKey)))
  const { ciphertext, iv } = await encryptAad(shared, plaintext, keyexAad(args.basePath, args.fromId, args.toId))
  plaintext.fill(0)
  const msg: KeyExchangeMessage = {
    v: WIRE_VERSION,
    fromId: args.fromId,
    toId: args.toId,
    timestamp: args.timestamp,
    senderPublicKey: await exportKey(args.ecdh.publicKey),
    identityKey: args.identity.publicJwk,
    encryptedKey: toBase64(ciphertext),
    iv: toBase64(iv),
    sig: '',
  }
  const input = await keyexSigningInput(args.basePath, msg)
  msg.sig = await signB64(args.identity.privateKey, input)
  if (args.passwordHash) msg.proof = await passwordProof(args.passwordHash, input)
  return msg
}

/**
 * Whether a key exchange message is for `me`, from someone else, and its
 * signature and (password-gated sessions) password proof hold.
 */
export async function checkKeyExchange(
  basePath: string,
  me: string,
  m: KeyExchangeMessage,
  passwordHash?: string
): Promise<boolean> {
  if (!m.fromId || m.fromId === me || m.toId !== me) return false
  const input = await keyexSigningInput(basePath, m)
  if (!(await verifyB64(m.identityKey, input, m.sig))) return false
  return proofMatches(passwordHash, input, m.proof)
}

/** Open a checked key exchange message: the group key. */
export async function open(
  basePath: string,
  me: string,
  m: KeyExchangeMessage,
  ecdhPrivateKey: CryptoKey
): Promise<CryptoKey> {
  const shared = await deriveSharedKey(ecdhPrivateKey, await importECDHPublicKey(m.senderPublicKey))
  const plain = await decryptAad(shared, fromBase64(m.encryptedKey), fromBase64(m.iv), keyexAad(basePath, m.fromId, me))
  const jwk = JSON.parse(new TextDecoder().decode(plain))
  plain.fill(0)
  return importGroupKey(jwk)
}

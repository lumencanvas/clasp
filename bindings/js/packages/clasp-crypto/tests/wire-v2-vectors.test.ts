import { describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import {
  announceInput,
  keyexInput,
  envelopeAad,
  keyexAad,
  encryptAad,
  decryptAad,
  passwordProof,
  importIdentityPrivateKey,
  signB64,
  verifyB64,
} from '../src/wire'
import { toBase64, fromBase64, fingerprint } from '../src/primitives'

// Shared with the Rust suite (crates/clasp-crypto/tests/wire_v2_vectors_test.rs).
const vectorsPath = fileURLToPath(
  new URL('../../../../../crates/clasp-crypto/tests/vectors/e2e-v2.json', import.meta.url)
)
const v = JSON.parse(readFileSync(vectorsPath, 'utf8'))
const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes)

async function aesKey(): Promise<CryptoKey> {
  return crypto.subtle.importKey('raw', fromBase64(v.aesKey), 'AES-GCM', false, ['encrypt', 'decrypt'])
}

describe('wire v2 shared vectors', () => {
  it('builds the same signing inputs and AAD as Rust', () => {
    expect(text(announceInput('/rooms/r1', 'alice', 1765400000000, 'ab12 cd34'))).toBe(v.announceInput)
    expect(text(announceInput('/rooms/r1', 'alice', 1765400000000, 'ab12 cd34', v.proof))).toBe(
      v.signedAnnounceInput
    )
    expect(text(keyexInput('/rooms/r1', 'alice', 'bob', 1765400000000, 'ab12 cd34', 'AAAA', 'BBBB'))).toBe(
      v.keyexInput
    )
    expect(text(envelopeAad('/rooms/r1/msg', 'alice'))).toBe(v.envelopeAad)
    expect(text(keyexAad('/rooms/r1', 'alice', 'bob'))).toBe(v.sealedKeyAad)
  })

  it('pins the same identity key fingerprint', async () => {
    expect(await fingerprint(v.identityJwk)).toBe(v.identityFingerprint)
  })

  it('computes the same password proof', async () => {
    const proof = await passwordProof(v.passwordHash, new TextEncoder().encode(v.announceInput))
    expect(proof).toBe(v.proof)
  })

  it('encrypts with AAD to the same ciphertext and refuses a moved one', async () => {
    const key = await aesKey()
    const aad = envelopeAad('/rooms/r1/msg', 'alice')
    const { ciphertext } = await encryptAad(key, new TextEncoder().encode(v.plaintext), aad, fromBase64(v.iv))
    expect(toBase64(ciphertext)).toBe(v.ciphertext)
    const plain = await decryptAad(key, fromBase64(v.ciphertext), fromBase64(v.iv), aad)
    expect(text(plain)).toBe('hello')
    await expect(
      decryptAad(key, fromBase64(v.ciphertext), fromBase64(v.iv), envelopeAad('/rooms/r1/msg', 'mallory'))
    ).rejects.toThrow()
  })

  it('accepts the Rust signature and makes one Rust accepts', async () => {
    const data = new TextEncoder().encode(v.signedAnnounceInput)
    expect(await verifyB64(v.identityJwk, data, v.rustSignature)).toBe(true)
    expect(await verifyB64(v.identityJwk, data, v.jsSignature)).toBe(true)
    const forged = new TextEncoder().encode(v.signedAnnounceInput.replace('alice', 'mallo'))
    expect(await verifyB64(v.identityJwk, forged, v.rustSignature)).toBe(false)
    const key = await importIdentityPrivateKey(v.identityJwk)
    expect(await verifyB64(v.identityJwk, data, await signB64(key, data))).toBe(true)
  })
})

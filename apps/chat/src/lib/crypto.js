/**
 * Web Crypto helpers: password hashing and message signing (ECDSA P-256).
 * Room E2E encryption is in @clasp-to/crypto (see composables/useCrypto.js).
 */

/**
 * Export a CryptoKey to a JSON-safe format (JWK).
 */
export async function exportKey(key) {
  return crypto.subtle.exportKey('jwk', key)
}

/**
 * Hash a password with PBKDF2 (SHA-256, 600k iterations per OWASP 2024).
 * Returns base64 hash string.
 */
export async function hashPassword(password, salt) {
  const encoder = new TextEncoder()
  const keyMaterial = await crypto.subtle.importKey(
    'raw',
    encoder.encode(password),
    'PBKDF2',
    false,
    ['deriveBits']
  )
  const bits = await crypto.subtle.deriveBits(
    {
      name: 'PBKDF2',
      salt: encoder.encode(salt),
      iterations: 600000,
      hash: 'SHA-256',
    },
    keyMaterial,
    256
  )
  return arrayBufferToBase64(bits)
}

/**
 * Generate a random salt string (base64-encoded 16 bytes).
 */
export function generateSalt() {
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  return arrayBufferToBase64(bytes.buffer)
}

/**
 * Generate an ECDSA P-256 key pair for message signing.
 * Private key is non-extractable for security.
 */
export async function generateSigningKeyPair() {
  const keyPair = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' },
    false,
    ['sign', 'verify']
  )
  return {
    publicKey: keyPair.publicKey,
    privateKey: keyPair.privateKey,
  }
}

/**
 * Sign data with an ECDSA P-256 private key.
 * @param {CryptoKey} privateKey - ECDSA private key
 * @param {string} data - string data to sign
 * @returns {string} base64-encoded signature
 */
export async function signData(privateKey, data) {
  const encoded = new TextEncoder().encode(data)
  const signature = await crypto.subtle.sign(
    { name: 'ECDSA', hash: 'SHA-256' },
    privateKey,
    encoded
  )
  return arrayBufferToBase64(signature)
}

/**
 * Verify an ECDSA P-256 signature.
 * @param {CryptoKey} publicKey - ECDSA public key
 * @param {string} data - original string data
 * @param {string} signature - base64-encoded signature
 * @returns {boolean}
 */
export async function verifySignature(publicKey, data, signature) {
  const encoded = new TextEncoder().encode(data)
  const sigBytes = base64ToArrayBuffer(signature)
  return crypto.subtle.verify(
    { name: 'ECDSA', hash: 'SHA-256' },
    publicKey,
    sigBytes,
    encoded
  )
}

/**
 * Import an ECDSA public key from JWK format.
 */
export async function importSigningPublicKey(jwk) {
  return crypto.subtle.importKey(
    'jwk', jwk,
    { name: 'ECDSA', namedCurve: 'P-256' },
    true,
    ['verify']
  )
}


export function arrayBufferToBase64(buffer) {
  const bytes = new Uint8Array(buffer)
  let binary = ''
  for (let i = 0; i < bytes.byteLength; i++) {
    binary += String.fromCharCode(bytes[i])
  }
  return btoa(binary)
}

export function base64ToArrayBuffer(base64) {
  const binary = atob(base64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i)
  }
  return bytes
}

import { generateECDHKeyPair, exportKey } from '../src/primitives'
import { generateIdentityKeyPair, publicJwk } from '../src/wire'
import { announcement, type PublicKeyAnnouncement } from '../src/signed'

/** A signed announcement by `peerId` under a new identity key each call. */
export async function signedAnn(
  basePath: string,
  peerId: string,
  timestamp: number = Date.now(),
  passwordHash?: string
): Promise<PublicKeyAnnouncement> {
  const id = await generateIdentityKeyPair()
  const identity = { privateKey: id.privateKey, publicJwk: publicJwk(await exportKey(id.privateKey)) }
  const ecdh = await generateECDHKeyPair()
  return announcement(basePath, peerId, identity, await exportKey(ecdh.publicKey), timestamp, passwordHash)
}

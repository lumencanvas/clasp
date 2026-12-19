import { afterEach, describe, expect, it, vi } from 'vitest'
import { tokenScopes } from '../src/auth'
import { Device } from '../src/device'
import { EasyClient } from '../src/easy'

const client = () => new EasyClient({ session: 's' } as any, 'ws://localhost:7330')

function answer(body: unknown) {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => new Response(JSON.stringify(body)))
  vi.stubGlobal('fetch', fetch)
  return fetch
}

function signedToken(claims: object): string {
  return `rtk_${Buffer.from(JSON.stringify(claims)).toString('base64url')}.c2ln`
}

afterEach(() => vi.unstubAllGlobals())

describe('accounts on the auth server', () => {
  it('register() refuses to ask without a username and password', async () => {
    const fetch = answer({})
    await expect(client().register({ name: 'Lamp', scopes: ['write:/**'] } as any)).rejects.toThrow(
      'needs a username and a password',
    )
    expect(fetch).not.toHaveBeenCalled()
  })

  it('a guest can come back, or sign up, as the same user', async () => {
    const fetch = answer({ user_id: 'u1', token: 'cpsk_x', username: 'Ann', guest_secret: 'proof' })
    const guest = await client().guest({ name: 'Ann' })
    expect(guest.guestSecret).toBe('proof')

    await client().register({ username: 'ann', password: 'secret', userId: guest.id, guestSecret: guest.guestSecret })
    expect(JSON.parse(fetch.mock.calls[1][1].body as string)).toEqual({
      username: 'ann',
      password: 'secret',
      user_id: 'u1',
      guest_secret: 'proof',
    })
  })

  it('scopes are the granted ones, or undefined when the relay does not say', async () => {
    answer({ user_id: 'u1', token: 'cpsk_x', username: 'ann' })
    expect((await client().guest()).scopes).toBeUndefined()

    answer({ user_id: 'u1', token: signedToken({ sub: 'u1', scopes: ['read:/é/**'] }), username: 'ann' })
    expect((await client().guest()).scopes).toEqual(['read:/é/**'])
  })

  it('tokenScopes() survives a damaged token', () => {
    expect(tokenScopes('rtk_%%%.x')).toBeUndefined()
    expect(tokenScopes(signedToken({ scopes: 'all' }))).toBeUndefined()
  })

  it('logout() sends the device token', async () => {
    const fetch = answer({ revoked: 1 })
    await new Device({ id: 'u1', token: 'cpsk_x', url: 'ws://h:7330', authUrl: 'http://h:7350' }).logout()
    const [url, init] = fetch.mock.calls[0]
    expect(url).toBe('http://h:7350/auth/logout')
    expect(init.headers).toEqual({ Authorization: 'Bearer cpsk_x' })
  })
})

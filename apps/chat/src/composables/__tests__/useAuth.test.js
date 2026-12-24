import { describe, it, expect, vi, beforeEach } from 'vitest'
import { AUTH_API_URL } from '../../lib/constants.js'

describe('useAuth logout', () => {
  beforeEach(() => {
    vi.resetModules()
    localStorage.clear()
  })

  it('revokes the token on the relay and forgets it locally', async () => {
    localStorage.setItem('clasp-chat-token', 'cpsk_abcdef')
    const fetch = vi.fn(() => Promise.resolve({ ok: true }))
    vi.stubGlobal('fetch', fetch)
    const { useAuth } = await import('../useAuth.js')
    const auth = useAuth()
    auth.logout()
    expect(fetch).toHaveBeenCalledWith(`${AUTH_API_URL}/auth/logout`, {
      method: 'POST',
      headers: { Authorization: 'Bearer cpsk_abcdef' },
    })
    expect(auth.token.value).toBe(null)
    expect(localStorage.getItem('clasp-chat-token')).toBe(null)
    vi.unstubAllGlobals()
  })

  it('signs out locally even when the relay cannot be reached', async () => {
    localStorage.setItem('clasp-chat-token', 'cpsk_abcdef')
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))))
    const { useAuth } = await import('../useAuth.js')
    const auth = useAuth()
    auth.logout()
    expect(auth.isAuthenticated.value).toBe(false)
    vi.unstubAllGlobals()
  })

  it('sends nothing when there is no token', async () => {
    const fetch = vi.fn()
    vi.stubGlobal('fetch', fetch)
    const { useAuth } = await import('../useAuth.js')
    useAuth().logout()
    expect(fetch).not.toHaveBeenCalled()
    vi.unstubAllGlobals()
  })
})

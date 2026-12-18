import { describe, it, expect, vi } from 'vitest'
import { isKickForThisVisit, watchKick, KICK_CLOCK_SKEW_MS } from '../kickWatch.js'

describe('kickWatch', () => {
  const joinedAt = 1_000_000

  it('applies a kick made during this visit', () => {
    expect(isKickForThisVisit({ timestamp: joinedAt + 5 }, joinedAt)).toBe(true)
  })

  it('applies a kick a little older than the arrival (clock skew)', () => {
    expect(isKickForThisVisit({ timestamp: joinedAt - KICK_CLOCK_SKEW_MS }, joinedAt)).toBe(true)
  })

  it('ignores an old kick, a cleared one and junk', () => {
    expect(isKickForThisVisit({ timestamp: joinedAt - KICK_CLOCK_SKEW_MS - 1 }, joinedAt)).toBe(false)
    expect(isKickForThisVisit(null, joinedAt)).toBe(false)
    expect(isKickForThisVisit({ timestamp: 'soon' }, joinedAt)).toBe(false)
  })

  it('subscribes to the member\'s own kick address and fires once', () => {
    let deliver
    const subscribe = vi.fn((address, cb) => { deliver = cb; return () => {} })
    const onKicked = vi.fn()
    watchKick({ subscribe, roomAddress: '/chat/room/r1', userId: 'u1', joinedAt, onKicked })
    expect(subscribe).toHaveBeenCalledWith('/chat/room/r1/kicks/u1', expect.any(Function))
    deliver({ timestamp: joinedAt - KICK_CLOCK_SKEW_MS - 1 })
    expect(onKicked).not.toHaveBeenCalled()
    deliver({ timestamp: joinedAt + 1 })
    deliver({ timestamp: joinedAt + 2 })
    expect(onKicked).toHaveBeenCalledTimes(1)
  })
})

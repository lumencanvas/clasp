import { describe, expect, it } from 'vitest'
import { createRequestTracker } from '../../electron/ipc/requests.js'

describe('createRequestTracker', () => {
  it('gives each request its own answer', async () => {
    const tracker = createRequestTracker()
    const ids: string[] = []
    const a = tracker.request((id: string) => ids.push(id))
    const b = tracker.request((id: string) => ids.push(id))
    expect(tracker.handle({ type: 'ok', data: {} })).toBe(false) // no id: another request's
    expect(tracker.handle({ type: 'error', request_id: ids[1], message: 'no output' })).toBe(true)
    expect(tracker.handle({ type: 'ok', request_id: ids[0], data: { sent: true } })).toBe(true)
    await expect(a).resolves.toEqual({ sent: true })
    await expect(b).rejects.toThrow('no output')
    expect(tracker.size()).toBe(0)
  })

  it('fails what is never answered or cannot be sent', async () => {
    const tracker = createRequestTracker(10)
    await expect(tracker.request(() => {})).rejects.toThrow('did not answer')
    await expect(tracker.request(() => { throw new Error('not running') })).rejects.toThrow('not running')
    const pending = tracker.request(() => {})
    tracker.failAll('exited')
    await expect(pending).rejects.toThrow('exited')
  })

  it('waits longer for a request that says so', async () => {
    const tracker = createRequestTracker(10)
    let id = ''
    const slow = tracker.request((given: string) => { id = given }, 200)
    await new Promise((r) => setTimeout(r, 30))
    tracker.handle({ type: 'ok', request_id: id, data: { found: [] } })
    await expect(slow).resolves.toEqual({ found: [] })
  })
})

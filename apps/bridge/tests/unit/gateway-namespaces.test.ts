import { describe, expect, it } from 'vitest'
import { namespaceTaken } from '../../electron/ipc/gateway-namespaces.js'

const s7 = (id: string, extra: Record<string, unknown> = {}) =>
  ({ id, name: id, type: 's7', routerId: 'studio', ...extra })

describe('gateways on one router', () => {
  it('may not share a namespace', () => {
    const why = namespaceTaken(s7('b', { namespace: '/s7/line-1-plc' }), [s7('a', { namespace: '/s7/line-1-plc/' })])
    expect(why).toContain('"a" publishes in /s7/line-1-plc already')
  })

  it('share the default namespace only once', () => {
    expect(namespaceTaken(s7('b'), [s7('a')])).toContain('/s7')
  })

  it('are left alone in namespaces of their own, on other routers, or beside other bridges', () => {
    expect(namespaceTaken(s7('b', { namespace: '/s7/b' }), [s7('a', { namespace: '/s7/a' })])).toBeNull()
    expect(namespaceTaken(s7('b'), [s7('a', { routerId: 'remote' })])).toBeNull()
    expect(namespaceTaken(s7('b'), [{ id: 'osc', type: 'osc', namespace: '/s7', routerId: 'studio' }])).toBeNull()
    expect(namespaceTaken(s7('a'), [s7('a')])).toBeNull()
    expect(namespaceTaken({ id: 'o', type: 'osc' }, [s7('a')])).toBeNull()
  })
})

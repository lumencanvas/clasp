import { describe, it, expect, vi, beforeEach } from 'vitest'
import { ref } from 'vue'

// Room meta writes: the relay accepts them only from the creator, and only
// when they keep creatorId. A write built on a meta that has not arrived
// would drop it and lock the creator out, so none is sent.

const mockSet = vi.fn()
const mockGet = vi.fn()
const mockSubscribe = vi.fn(() => vi.fn())
const mockConnected = ref(true)
const mockUserId = ref('user-1')
const mockCurrentRoom = ref({ creatorId: 'user-1', name: 'room' })

vi.mock('../useClasp.js', () => ({
  useClasp: () => ({
    connected: mockConnected,
    set: mockSet,
    get: mockGet,
    emit: vi.fn(),
    subscribe: mockSubscribe,
  }),
}))
vi.mock('../useIdentity.js', () => ({ useIdentity: () => ({ userId: mockUserId }) }))
vi.mock('../useRooms.js', () => ({
  useRooms: () => ({ currentRoom: mockCurrentRoom, updateRoomData: vi.fn() }),
}))
vi.mock('../useCrypto.js', () => ({
  useCrypto: () => ({ isEncrypted: vi.fn(() => false), rotateRoomKey: vi.fn(), removePeerKey: vi.fn() }),
}))

import { useAdmin } from '../useAdmin.js'

const metaWrites = () => mockSet.mock.calls.filter(c => c[0].endsWith('/meta'))
const stored = { name: 'room', creatorId: 'user-1', passwordSalt: 's', passwordCheck: 'c' }

describe('useAdmin room meta writes', () => {
  const roomId = ref('room-1')

  beforeEach(() => {
    vi.clearAllMocks()
    mockUserId.value = 'user-1'
    mockCurrentRoom.value = { creatorId: 'user-1', name: 'room' }
  })

  it('sends nothing before the room meta has arrived', () => {
    const { updateRoomName, togglePublic, updatePassword } = useAdmin(roomId)
    updateRoomName('new')
    togglePublic(false)
    updatePassword(null)
    expect(metaWrites()).toHaveLength(0)
  })

  it('keeps creatorId and the password fields on a rename', () => {
    const admin = useAdmin(roomId)
    admin.roomMeta.value = { ...stored }
    admin.updateRoomName('new')
    expect(metaWrites()[0][1]).toEqual({ ...stored, name: 'new' })
  })

  it('does not offer a rename to an admin who is not the creator', () => {
    mockUserId.value = 'user-2'
    const admin = useAdmin(roomId)
    admin.adminList.value = new Map([['user-2', { role: 'admin' }]])
    admin.roomMeta.value = { ...stored }
    admin.updateRoomName('new')
    expect(metaWrites()).toHaveLength(0)
  })

  it('marks the room encrypted on top of the stored meta', async () => {
    mockGet.mockResolvedValue({ ...stored })
    const { markEncrypted } = useAdmin(roomId)
    await markEncrypted()
    expect(metaWrites()[0][1]).toEqual({ ...stored, encrypted: true })
  })
})

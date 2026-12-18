/**
 * Kicks. The room's creator or an admin writes
 * `/chat/room/{roomId}/kicks/{userId}` (the relay refuses anyone else). The
 * kicked member's app leaves the room when it sees a kick newer than its own
 * arrival; joining again later works, because that kick is then older. A
 * kick asks the app to leave; a ban is what the relay enforces.
 */

/**
 * The kick's time comes from the admin's clock and the visit's from this
 * one, so a kick up to this much older than the arrival still applies. A
 * member who comes back within it is asked to leave again.
 */
export const KICK_CLOCK_SKEW_MS = 30000

/** Whether `kick` applies to a visit that began at `joinedAt` (ms). */
export function isKickForThisVisit(kick, joinedAt) {
  if (!kick || typeof kick !== 'object') return false
  const at = Number(kick.timestamp)
  return Number.isFinite(at) && at >= joinedAt - KICK_CLOCK_SKEW_MS
}

/**
 * Watch the kick record for `userId` in `roomId` and call `onKicked` once
 * when one applies to this visit. Returns the unsubscribe function.
 */
export function watchKick({ subscribe, roomAddress, userId, joinedAt, onKicked }) {
  let fired = false
  return subscribe(`${roomAddress}/kicks/${userId}`, (kick) => {
    if (fired || !isKickForThisVisit(kick, joinedAt)) return
    fired = true
    onKicked(kick)
  })
}

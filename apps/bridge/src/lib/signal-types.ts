// The five signal types as the patchbay names them. Each has a pigment,
// so a cable's color always says what kind of signal it carries.

export type SigType = 'value' | 'hit' | 'flow' | 'move' | 'clip'

export const SIG_TYPES: Record<SigType, { label: string; means: string; short: string; clasp: string; qos: string }> = {
  value: { label: 'Value', means: 'a level that holds until it changes', short: 'holds', clasp: 'param', qos: 'Confirm' },
  hit: { label: 'Hit', means: 'a one-shot trigger', short: 'one shot', clasp: 'event', qos: 'Confirm' },
  flow: { label: 'Flow', means: 'fast data that can skip frames', short: 'fast', clasp: 'stream', qos: 'Fire' },
  move: { label: 'Move', means: 'a touch or drag with a start and an end', short: 'drag', clasp: 'gesture', qos: 'Fire' },
  clip: { label: 'Clip', means: 'a recorded sequence that plays back', short: 'playback', clasp: 'timeline', qos: 'Commit' },
}

export const SIG_ORDER: SigType[] = ['value', 'hit', 'flow', 'move', 'clip']

export function sigColor(type: SigType): string {
  return `var(--sig-${type})`
}

/**
 * The type a signal most likely is, from where it came from and what it
 * holds. A guess the user can change in Pro.
 */
export function guessType(protocol: string | undefined, address: string, value: unknown): SigType {
  if (protocol === 'midi' && /\/note$/.test(address)) return 'hit'
  if (/\/(note|trigger|cue|go|hit|button|btn|push|press|tap|bang|fire)\d*(\/|$)/i.test(address)) return 'hit'
  if (typeof value === 'boolean') return 'hit'
  if (value && typeof value === 'object') {
    const v = value as Record<string, unknown>
    if ('phase' in v || 'gesture' in v) return 'move'
    if (Array.isArray(value) && value.length === 2 && value.every((n) => typeof n === 'number')) return 'move'
    if ('note' in v || 'velocity' in v) return 'hit'
  }
  if (/\/(xy|touch|pad\d*\/xy|gesture)(\/|$)/i.test(address)) return 'move'
  if (/\/(accel|gyro|imu|stream|audio|level|rms|sensor)(\/|$)/i.test(address)) return 'flow'
  return 'value'
}

/** The native range of a source, for the shaping defaults. */
export function nativeRange(protocol: string | undefined, address: string): { min: number; max: number; unit: string } {
  if (protocol === 'midi') {
    if (/\/bend$/.test(address)) return { min: 0, max: 16383, unit: '' }
    return { min: 0, max: 127, unit: '' }
  }
  if (protocol === 'artnet' || protocol === 'sacn' || protocol === 'dmx') return { min: 0, max: 255, unit: '' }
  return { min: 0, max: 1, unit: '' }
}

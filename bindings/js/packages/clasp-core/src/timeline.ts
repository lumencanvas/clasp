/**
 * A timeline as a CLASP value, the form it takes on the wire. The value of
 * a Timeline PUBLISH is a map:
 *
 * ```text
 * {
 *   keyframes: [{ time, value, easing, bezier? }, ...],
 *   loop: boolean,
 *   start_time?: number,   // router clock, microseconds
 *   duration?: number,     // microseconds
 * }
 * ```
 *
 * Subscribers get that map as the value; `timelineFrom(value)` reads it.
 */

import type { TimelineKeyframe, Value } from './types';

/** A timeline: keyframes with times in microseconds from its start. */
export interface Timeline {
  keyframes: TimelineKeyframe[];
  loop: boolean;
  /** When it starts, by the router's clock (`client.time()`), in microseconds. */
  startTime?: number;
  /** Its length in microseconds, if not the last keyframe's time. */
  duration?: number;
}

const EASINGS = ['linear', 'ease-in', 'ease-out', 'ease-in-out', 'step', 'cubic-bezier'];

/** The map a Timeline PUBLISH carries for `timeline`. */
export function timelineValue(timeline: Timeline): Value {
  const keyframes: Value[] = timeline.keyframes.map((k) => {
    const frame: { [key: string]: Value } = {
      time: k.time,
      value: k.value,
      easing: k.easing ?? 'linear',
    };
    if (k.bezier) frame.bezier = [...k.bezier];
    return frame;
  });
  const map: { [key: string]: Value } = { keyframes, loop: timeline.loop };
  if (timeline.startTime !== undefined) map.start_time = timeline.startTime;
  if (timeline.duration !== undefined) map.duration = timeline.duration;
  return map;
}

function isMap(value: Value | undefined): value is { [key: string]: Value } {
  return (
    typeof value === 'object' &&
    value !== null &&
    !Array.isArray(value) &&
    !(value instanceof Uint8Array)
  );
}

function micros(value: Value | undefined): number | undefined | null {
  if (value === undefined || value === null) return undefined;
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 ? value : null;
}

/**
 * The timeline a Timeline PUBLISH's value describes, or null if it is not
 * one (not a map, no keyframes, a keyframe without time and value, an
 * unknown easing).
 */
export function timelineFrom(value: Value): Timeline | null {
  if (!isMap(value) || !Array.isArray(value.keyframes)) return null;
  const keyframes: TimelineKeyframe[] = [];
  for (const frame of value.keyframes) {
    if (!isMap(frame) || !('value' in frame)) return null;
    const time = micros(frame.time);
    if (time === undefined || time === null) return null;
    const easing = frame.easing ?? 'linear';
    if (typeof easing !== 'string' || !EASINGS.includes(easing)) return null;
    const keyframe: TimelineKeyframe = {
      time,
      value: frame.value,
      easing: easing as TimelineKeyframe['easing'],
    };
    const bezier = frame.bezier;
    if (bezier !== undefined && bezier !== null) {
      if (!Array.isArray(bezier) || bezier.length !== 4) return null;
      if (!bezier.every((p) => typeof p === 'number')) return null;
      keyframe.bezier = bezier as [number, number, number, number];
    }
    keyframes.push(keyframe);
  }
  const loop = value.loop ?? false;
  if (typeof loop !== 'boolean') return null;
  const startTime = micros(value.start_time);
  const duration = micros(value.duration);
  if (startTime === null || duration === null) return null;
  const timeline: Timeline = { keyframes, loop };
  if (startTime !== undefined) timeline.startTime = startTime;
  if (duration !== undefined) timeline.duration = duration;
  return timeline;
}

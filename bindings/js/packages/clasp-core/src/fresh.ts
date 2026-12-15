// Which cached values are current. The router sends a change only to the
// subscriptions it matches, so a value cached any other way (the snapshot
// after WELCOME, the reply to an earlier GET) can be out of date.

import { matchPattern } from './pattern';

/**
 * Whether one of `subscriptions` keeps the cached value of `address`
 * current: it matches the address and asks for every change. The router
 * applies the loosest limits of a connection's matching subscriptions, so
 * one without `epsilon` is enough; `maxRate` only delays the last value.
 */
export function keptCurrent(
  subscriptions: Iterable<{ pattern: string; limits?: { epsilon?: number } }>,
  address: string,
): boolean {
  for (const sub of subscriptions) {
    if (sub.limits?.epsilon === undefined && matchPattern(sub.pattern, address)) return true;
  }
  return false;
}

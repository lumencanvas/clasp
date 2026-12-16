// The feature byte of HELLO and WELCOME: one bit per feature, the same
// bits for the signal types and different ones below them. A decoder
// ignores a bit it does not know, so a new feature takes a spare bit.

/** A feature's name and bit, highest bit first (the order they decode in). */
type Table = ReadonlyArray<readonly [string, number]>;

const SIGNALS: Table = [
  ['param', 0x80],
  ['event', 0x40],
  ['stream', 0x20],
  ['gesture', 0x10],
  ['timeline', 0x08],
];

/** HELLO: `noack` asks for no ACK per SET, `notfound` for ERROR 201 on a GET miss. */
export const HELLO_FEATURES: Table = [...SIGNALS, ['noack', 0x02], ['notfound', 0x01]];

/** WELCOME: `resume` is the router's event log, `getid` that it echoes GET ids. */
export const WELCOME_FEATURES: Table = [...SIGNALS, ['resume', 0x02], ['getid', 0x01]];

/** The feature byte for `features`; a name not in `table` is left out. */
export function featureBits(features: readonly string[], table: Table): number {
  let bits = 0;
  for (const [name, bit] of table) {
    if (features.includes(name)) bits |= bit;
  }
  return bits;
}

/** The features a feature byte lists, in bit order. */
export function featureNames(bits: number, table: Table): string[] {
  return table.filter(([, bit]) => bits & bit).map(([name]) => name);
}

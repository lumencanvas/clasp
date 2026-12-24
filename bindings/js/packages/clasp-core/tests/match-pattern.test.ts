import { describe, it, expect } from 'vitest';
import { matchPattern } from '../src/pattern';

/**
 * Segment matching as the router delivers: `*` is one segment, `**` zero or
 * more segments in the middle of a pattern and one or more at its end.
 */
function reference(pattern: string[], address: string[]): boolean {
  if (pattern.length === 0) return address.length === 0;
  const [head, ...rest] = pattern;
  if (head === '**') {
    if (rest.length === 0) return address.length > 0;
    for (let k = 0; k <= address.length; k++) {
      if (reference(rest, address.slice(k))) return true;
    }
    return false;
  }
  if (address.length === 0) return false;
  return (head === '*' || head === address[0]) && reference(rest, address.slice(1));
}

function sequences(alphabet: string[], max: number): string[][] {
  const all: string[][] = [];
  let level: string[][] = [[]];
  for (let n = 0; n < max; n++) {
    level = level.flatMap((prefix) => alphabet.map((seg) => [...prefix, seg]));
    all.push(...level);
  }
  return all;
}

describe('Subscription pattern matching', () => {
  it('matches the router on every short pattern and address', () => {
    const wrong: string[] = [];
    for (const pattern of sequences(['a', 'b', '*', '**'], 4)) {
      for (const address of sequences(['a', 'b', 'c'], 4)) {
        const p = `/${pattern.join('/')}`;
        const a = `/${address.join('/')}`;
        if (matchPattern(p, a) !== reference(pattern, address)) wrong.push(`${p} ${a}`);
      }
    }
    expect(wrong.slice(0, 20)).toEqual([]);
  });

  it('needs a segment for a trailing ** and none for one in the middle', () => {
    expect(matchPattern('/lights/**', '/lights')).toBe(false);
    expect(matchPattern('/lights/**', '/lights/a/b')).toBe(true);
    expect(matchPattern('/lumen/**/opacity', '/lumen/opacity')).toBe(true);
    expect(matchPattern('/lumen/**/opacity', '/lumen/scene/0/opacity')).toBe(true);
    expect(matchPattern('/lumen/**/opacity', '/lumen/xopacity')).toBe(false);
  });

  it('matches part of a segment and takes other characters literally', () => {
    expect(matchPattern('/zone5*/level', '/zone5/level')).toBe(true);
    expect(matchPattern('/zone5*/level', '/zone51/level')).toBe(true);
    expect(matchPattern('/zone5*/level', '/zone/level')).toBe(false);
    expect(matchPattern('/sensor.temp', '/sensorxtemp')).toBe(false);
    expect(matchPattern('/a+b/(c)', '/a+b/(c)')).toBe(true);
  });

  it('keeps a ** inside a segment within it, as the router does', () => {
    expect(matchPattern('/a/b**', '/a/bc')).toBe(true);
    expect(matchPattern('/a/b**', '/a/bc/d')).toBe(false);
    expect(matchPattern('/a/**x', '/a/b/x')).toBe(false);
  });
});

describe('a pattern without the leading slash (deprecated)', () => {
  it('matches only addresses without one, as the router sends them to it', () => {
    expect(matchPattern('**', 'room/a')).toBe(true);
    expect(matchPattern('**', '/room/a')).toBe(false);
    expect(matchPattern('room/*', 'room/a')).toBe(true);
    expect(matchPattern('room/*', '/room/a')).toBe(false);
    expect(matchPattern('room/**', 'room/a/b')).toBe(true);
    expect(matchPattern('**', '')).toBe(false);
  });

  it('leaves slashed patterns to slashed addresses', () => {
    expect(matchPattern('/**', 'room/a')).toBe(false);
    expect(matchPattern('/room/*', 'room/a')).toBe(false);
  });
});

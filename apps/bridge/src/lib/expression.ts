// Expressions for the expression transform and the Pro shaping escape hatch:
// `value * 2`, `clamp(x, 0, 1)`, `sin(value * PI)`. A small parser compiles
// the text to a closure, so nothing goes through eval or new Function (the
// page's script-src 'self' forbids both, which is why the old transform
// never ran).

export type Compiled = (value: number) => number

const FUNCTIONS: Record<string, { args: [number, number]; fn: (...a: number[]) => number }> = {
  sin: { args: [1, 1], fn: Math.sin },
  cos: { args: [1, 1], fn: Math.cos },
  tan: { args: [1, 1], fn: Math.tan },
  abs: { args: [1, 1], fn: Math.abs },
  sqrt: { args: [1, 1], fn: Math.sqrt },
  floor: { args: [1, 1], fn: Math.floor },
  ceil: { args: [1, 1], fn: Math.ceil },
  round: { args: [1, 1], fn: Math.round },
  log: { args: [1, 1], fn: Math.log },
  exp: { args: [1, 1], fn: Math.exp },
  sign: { args: [1, 1], fn: Math.sign },
  pow: { args: [2, 2], fn: Math.pow },
  min: { args: [1, 16], fn: Math.min },
  max: { args: [1, 16], fn: Math.max },
  clamp: { args: [3, 3], fn: (v, lo, hi) => Math.min(hi, Math.max(lo, v)) },
  lerp: { args: [3, 3], fn: (a, b, t) => a + (b - a) * t },
  step: { args: [2, 2], fn: (edge, v) => (v >= edge ? 1 : 0) },
}

const CONSTANTS: Record<string, number> = { PI: Math.PI, E: Math.E, TAU: Math.PI * 2 }

type Token = { kind: 'num'; value: number } | { kind: 'name'; value: string } | { kind: 'op'; value: string }

function tokenize(text: string): Token[] {
  const tokens: Token[] = []
  let i = 0
  while (i < text.length) {
    const c = text[i]
    if (/\s/.test(c)) { i++; continue }
    const num = /^(\d+\.?\d*|\.\d+)(e[+-]?\d+)?/i.exec(text.slice(i))
    if (num) {
      tokens.push({ kind: 'num', value: Number(num[0]) })
      i += num[0].length
      continue
    }
    const name = /^[A-Za-z_][A-Za-z0-9_]*/.exec(text.slice(i))
    if (name) {
      tokens.push({ kind: 'name', value: name[0] })
      i += name[0].length
      continue
    }
    const op = /^(\*\*|<=|>=|==|!=|&&|\|\||[-+*/%^(),<>?:!])/.exec(text.slice(i))
    if (op) {
      tokens.push({ kind: 'op', value: op[0] })
      i += op[0].length
      continue
    }
    throw new Error(`Unexpected "${c}" at ${i + 1}`)
  }
  return tokens
}

/**
 * Compile `text`. `value` and `x` both name the incoming value. Throws
 * with a readable message when the text is not an expression.
 */
export function compileExpression(text: string): Compiled {
  const tokens = tokenize(text)
  let pos = 0
  const peek = () => tokens[pos]
  const isOp = (v: string) => peek()?.kind === 'op' && peek()!.value === v
  const expect = (v: string) => {
    if (!isOp(v)) throw new Error(`Expected "${v}"`)
    pos++
  }

  // Precedence, lowest first: ?:, ||, &&, comparisons, + -, * / %, unary, ^.
  function ternary(): Compiled {
    const cond = or()
    if (!isOp('?')) return cond
    pos++
    const a = ternary()
    expect(':')
    const b = ternary()
    return (v) => (cond(v) ? a(v) : b(v))
  }
  function or(): Compiled {
    let left = and()
    while (isOp('||')) {
      pos++
      const l = left, r = and()
      left = (v) => (l(v) || r(v) ? 1 : 0)
    }
    return left
  }
  function and(): Compiled {
    let left = compare()
    while (isOp('&&')) {
      pos++
      const l = left, r = compare()
      left = (v) => (l(v) && r(v) ? 1 : 0)
    }
    return left
  }
  function compare(): Compiled {
    let left = sum()
    for (;;) {
      const t = peek()
      if (t?.kind !== 'op' || !['<', '>', '<=', '>=', '==', '!='].includes(t.value)) return left
      pos++
      const l = left, r = sum(), op = t.value
      left = (v) => {
        const a = l(v), b = r(v)
        const yes = op === '<' ? a < b : op === '>' ? a > b : op === '<=' ? a <= b
          : op === '>=' ? a >= b : op === '==' ? a === b : a !== b
        return yes ? 1 : 0
      }
    }
  }
  function sum(): Compiled {
    let left = product()
    while (isOp('+') || isOp('-')) {
      const op = tokens[pos++].value
      const l = left, r = product()
      left = op === '+' ? (v) => l(v) + r(v) : (v) => l(v) - r(v)
    }
    return left
  }
  function product(): Compiled {
    let left = unary()
    while (isOp('*') || isOp('/') || isOp('%')) {
      const op = tokens[pos++].value
      const l = left, r = unary()
      left = op === '*' ? (v) => l(v) * r(v) : op === '/' ? (v) => l(v) / r(v) : (v) => l(v) % r(v)
    }
    return left
  }
  function unary(): Compiled {
    if (isOp('-')) { pos++; const a = unary(); return (v) => -a(v) }
    if (isOp('+')) { pos++; return unary() }
    if (isOp('!')) { pos++; const a = unary(); return (v) => (a(v) ? 0 : 1) }
    return power()
  }
  function power(): Compiled {
    const base = atom()
    if (isOp('^') || isOp('**')) {
      pos++
      const exp = unary()
      return (v) => Math.pow(base(v), exp(v))
    }
    return base
  }
  function atom(): Compiled {
    const t = peek()
    if (!t) throw new Error('The expression ends too soon')
    pos++
    if (t.kind === 'num') { const n = t.value; return () => n }
    if (t.kind === 'op' && t.value === '(') {
      const inner = ternary()
      expect(')')
      return inner
    }
    if (t.kind === 'name') {
      if (t.value === 'value' || t.value === 'x') return (v) => v
      // Own names only: `constructor` or `toString` must not reach the
      // prototype of the lookup objects.
      if (Object.hasOwn(CONSTANTS, t.value)) { const n = CONSTANTS[t.value]; return () => n }
      const f = Object.hasOwn(FUNCTIONS, t.value) ? FUNCTIONS[t.value] : undefined
      if (!f) throw new Error(`Unknown name "${t.value}"`)
      expect('(')
      const args: Compiled[] = []
      if (!isOp(')')) {
        args.push(ternary())
        while (isOp(',')) { pos++; args.push(ternary()) }
      }
      expect(')')
      if (args.length < f.args[0] || args.length > f.args[1]) {
        throw new Error(`${t.value} takes ${f.args[0] === f.args[1] ? f.args[0] : `${f.args[0]} or more`} values`)
      }
      return (v) => f.fn(...args.map((a) => a(v)))
    }
    throw new Error(`Unexpected "${t.value}"`)
  }

  if (!tokens.length) throw new Error('The expression is empty')
  const compiled = ternary()
  if (pos < tokens.length) throw new Error(`Unexpected "${tokens[pos].value}"`)
  return compiled
}

const cache = new Map<string, Compiled | Error>()

/** Run `text` on `value`, compiling once. Throws when it does not compile. */
export function evaluate(text: string, value: number): number {
  let entry = cache.get(text)
  if (!entry) {
    try {
      entry = compileExpression(text)
    } catch (e) {
      entry = e instanceof Error ? e : new Error(String(e))
    }
    if (cache.size > 256) cache.clear()
    cache.set(text, entry)
  }
  if (entry instanceof Error) throw entry
  return entry(value)
}

/** Why `text` does not compile, or null when it does. */
export function expressionProblem(text: string): string | null {
  try {
    compileExpression(text)
    return null
  } catch (e) {
    return e instanceof Error ? e.message : String(e)
  }
}

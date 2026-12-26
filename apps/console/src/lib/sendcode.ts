// The signal just sent from the console, as the lines a program would use
// to send the same thing. The address and value are the ones sent; the
// relay address is where the page found the WebSocket listener.

export type Send = { kind: 'set' | 'publish'; address: string; value: unknown; url: string; token: boolean }

const json = (v: unknown) => JSON.stringify(v)
const q = (s: string) => `'${s.replace(/\\/g, '\\\\').replace(/'/g, "\\'")}'`

function py(v: unknown): string {
  if (v === null) return 'None'
  if (v === true) return 'True'
  if (v === false) return 'False'
  if (Array.isArray(v)) return `[${v.map(py).join(', ')}]`
  if (typeof v === 'object') return `{${Object.entries(v as Record<string, unknown>).map(([k, x]) => `${q(k)}: ${py(x)}`).join(', ')}}`
  return typeof v === 'string' ? q(v) : json(v)
}

function rust(v: unknown): string {
  if (typeof v === 'number') return Number.isInteger(v) ? `${v}i64` : `${v}f64`
  if (typeof v === 'boolean') return String(v)
  if (typeof v === 'string') return json(v)
  return `serde_json::json!(${json(v)})`
}

export const languages = ['JavaScript', 'Python', 'Rust', 'CLI'] as const
export type Language = (typeof languages)[number]

export function code(lang: Language, s: Send): string {
  const set = s.kind === 'set'
  switch (lang) {
    case 'JavaScript':
      return `import { ClaspBuilder } from '@clasp-to/core'

const clasp = await new ClaspBuilder('${s.url}')${s.token ? `
  .withToken(process.env.CLASP_TOKEN)` : ''}
  .connect()
clasp.${set ? 'set' : 'emit'}(${q(s.address)}, ${json(s.value)})`
    case 'Python':
      return `import asyncio${s.token ? '\nimport os' : ''}
from clasp import Clasp

async def main():
    clasp = Clasp('${s.url}'${s.token ? ", token=os.environ['CLASP_TOKEN']" : ''})
    await clasp.connect()
    await clasp.${set ? 'set' : 'emit'}(${q(s.address)}, ${py(s.value)})

asyncio.run(main())`
    case 'Rust':
      return `let clasp = clasp_client::ClaspBuilder::new("${s.url}")${s.token ? `
    .token(&std::env::var("CLASP_TOKEN")?)` : ''}
    .connect()
    .await?;
clasp.${set ? 'set' : 'emit'}(${json(s.address)}, ${rust(s.value)}).await?;`
    case 'CLI': {
      const value = json(s.value).replace(/'/g, "'\\''")
      return `${s.token ? 'CLASP_TOKEN=... ' : ''}clasp pub -s ${s.url} ${s.address} '${value}'${set ? '' : ' --event'}`
    }
  }
}

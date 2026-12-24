import { createServer } from 'net'
import type { RelayConfig } from './types'

/**
 * Replace each port 0 with a free port. The relay binary accepts 0 but never
 * says which port it got, so the port is picked before it starts.
 */
export async function assignFreePorts(config: RelayConfig): Promise<RelayConfig> {
  const keys = (['port', 'authPort', 'healthPort'] as const).filter((key) => config[key] === 0)
  const ports = await freePorts(keys.length)
  return { ...config, ...Object.fromEntries(keys.map((key, i) => [key, ports[i]])) }
}

/** `count` different free ports, held open together while they are picked. */
async function freePorts(count: number): Promise<number[]> {
  const servers = Array.from({ length: count }, () => createServer())
  try {
    return await Promise.all(
      servers.map(
        (server) =>
          new Promise<number>((resolve, reject) => {
            server.once('error', reject)
            server.listen(0, () => resolve((server.address() as { port: number }).port))
          }),
      ),
    )
  } finally {
    await Promise.all(servers.map((server) => new Promise((done) => server.close(done))))
  }
}

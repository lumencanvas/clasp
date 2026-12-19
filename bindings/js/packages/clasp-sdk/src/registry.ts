/**
 * Entity registry client for the relay's admin API. Needs a relay started
 * with `--registry-db`, `--auth-port` and `--admin-port`, and an admin token
 * (`--admin-token`).
 */
export type EntityType = 'device' | 'user' | 'service' | 'router'
export type EntityStatus = 'active' | 'suspended' | 'revoked'

export interface Entity {
  id: string
  name: string
  entity_type: EntityType
  status: EntityStatus
  /** Left out by the relay when empty, like the three below */
  tags?: string[]
  namespaces?: string[]
  scopes?: string[]
  metadata?: Record<string, string>
}

/** A new entity. Its id comes from its key, so the key pair is made first, by the device. */
export interface NewEntity {
  name: string
  /** Ed25519 public key: 32 bytes, or 64 hex characters */
  publicKey: Uint8Array | string
  /** Default 'device' */
  type?: EntityType
  tags?: string[]
  namespaces?: string[]
  scopes?: string[]
  metadata?: Record<string, string>
}

export interface RegistryClientOptions {
  /** The relay's admin URL (`--admin-port`, on 127.0.0.1 by default), e.g. http://localhost:7370 */
  url: string
  /** Admin token for authentication */
  token: string
}

export class RegistryClient {
  private url: string
  private token: string

  constructor(options: RegistryClientOptions) {
    this.url = options.url.replace(/\/+$/, '')
    this.token = options.token
  }

  private async request(path: string, options: RequestInit = {}): Promise<Response> {
    const resp = await fetch(`${this.url}${path}`, {
      ...options,
      headers: {
        'Content-Type': 'application/json',
        'Authorization': `Bearer ${this.token}`,
        ...options.headers,
      },
    })
    if (!resp.ok) {
      const text = await resp.text()
      throw new Error(`${resp.status} ${resp.statusText}: ${text}`)
    }
    return resp
  }

  /** List entities, 100 at a time unless `limit` says otherwise. */
  async list(options: { offset?: number; limit?: number } = {}): Promise<Entity[]> {
    const query = new URLSearchParams()
    if (options.offset !== undefined) query.set('offset', String(options.offset))
    if (options.limit !== undefined) query.set('limit', String(options.limit))
    const suffix = query.toString() ? `?${query}` : ''
    return (await this.request(`/api/entities${suffix}`)).json()
  }

  async get(id: string): Promise<Entity> {
    return (await this.request(`/api/entities/${encodeURIComponent(id)}`)).json()
  }

  async create(entity: NewEntity): Promise<Entity> {
    const { name, publicKey, type = 'device', tags, namespaces, scopes, metadata } = entity
    const public_key = typeof publicKey === 'string' ? publicKey : toHex(publicKey)
    const resp = await this.request('/api/entities', {
      method: 'POST',
      body: JSON.stringify({ name, entity_type: type, public_key, tags, namespaces, scopes, metadata }),
    })
    return resp.json()
  }

  async updateStatus(id: string, status: EntityStatus): Promise<void> {
    await this.request(`/api/entities/${encodeURIComponent(id)}/status`, {
      method: 'PUT',
      body: JSON.stringify({ status }),
    })
  }

  async delete(id: string): Promise<void> {
    await this.request(`/api/entities/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    })
  }
}

function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

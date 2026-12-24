import { ClaspBuilder } from '@clasp-to/core'
import { authPost } from './auth'
import { EasyClient } from './easy'

/** Internal state for a Device. */
interface DeviceState {
  id: string
  token: string
  name?: string
  scopes?: string[]
  guestSecret?: string
  url: string
  authUrl: string
}

/**
 * An account or guest on the relay's auth server, with the token it was
 * issued. Made by `register()`, `login()` and `guest()`.
 */
export class Device {
  /** The user id, which `{userId}` in the relay's scope templates stands for. */
  readonly id: string
  readonly token: string
  readonly name: string | undefined
  /**
   * The scopes the relay granted, or undefined when it does not say. The
   * relay's app config decides them, never the client. Known for signed
   * tokens (`rtk_`, relays with `--token-signing-key`); a `cpsk_` token does
   * not show its scopes.
   */
  readonly scopes: string[] | undefined
  /** For a new guest: proves the id is yours. Pass it to a later `guest()` or `register()` to keep the id. */
  readonly guestSecret: string | undefined

  private url: string
  private authUrl: string

  constructor(state: DeviceState) {
    this.id = state.id
    this.token = state.token
    this.name = state.name
    this.scopes = state.scopes
    this.guestSecret = state.guestSecret
    this.url = state.url
    this.authUrl = state.authUrl
  }

  /** Connect to the router with this device's token. */
  async connect(): Promise<EasyClient> {
    const builder = new ClaspBuilder(this.url)
    if (this.name) builder.withName(this.name)
    builder.withToken(this.token)
    const client = await builder.connect()
    return new EasyClient(client, this.url, { authUrl: this.authUrl })
  }

  /**
   * End this device's token. The relay closes sessions that use it at its
   * next token check. A signed token (`rtk_`) cannot be ended early: the
   * relay refuses, and it lasts until it expires.
   */
  async logout(): Promise<void> {
    await authPost(`${this.authUrl}/auth/logout`, 'Logout', undefined, this.token)
  }
}

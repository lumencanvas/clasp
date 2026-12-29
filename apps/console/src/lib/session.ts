// Who is signed in, the theme and the detail level, shared by every page.

import { reactive, watch } from 'vue'
import { api, type ConsoleState, type HostBody, type Role } from './api'

const rank: Record<Role, number> = { viewer: 0, developer: 1, operator: 2, admin: 3 }

function savedTheme(): 'light' | 'dark' {
  const saved = localStorage.getItem('clasp-console-theme')
  if (saved === 'light' || saved === 'dark') return saved
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

export const app = reactive({
  loaded: false,
  state: null as ConsoleState | null,
  /** The host's listeners, settings and capabilities, loaded after sign-in. */
  host: null as HostBody | null,
  theme: savedTheme(),
  advanced: localStorage.getItem('clasp-console-detail') === 'advanced',
})

watch(() => app.theme, (theme) => {
  localStorage.setItem('clasp-console-theme', theme)
  document.documentElement.classList.toggle('t-dark', theme === 'dark')
}, { immediate: true })

watch(() => app.advanced, (advanced) => {
  localStorage.setItem('clasp-console-detail', advanced ? 'advanced' : 'simple')
})

export async function refresh(): Promise<ConsoleState> {
  app.state = await api.get<ConsoleState>('/state')
  app.loaded = true
  return app.state
}

/** Whether the person signed in may take `action`, as the server decides. */
export function allows(action: string): boolean {
  return !!app.state?.actions?.includes(action)
}

/** Whether this host has `capability` turned on. */
export function has(capability: string): boolean {
  return !!app.host?.capabilities?.includes(capability)
}

export async function loadHost(): Promise<HostBody | null> {
  app.host = await api.get<HostBody>('/host').catch(() => app.host)
  return app.host
}

/** A developer's namespaces; empty for anyone not limited to some. */
export function myNamespaces(): string[] {
  const me = app.state?.me
  return me?.role === 'developer' ? me.namespaces ?? [] : []
}

/** The pattern for "everything I may see": a developer's first namespace. */
export function home(): string {
  const mine = myNamespaces()
  return mine.length ? `${mine[0]}/**` : '/**'
}

/** Every pattern the caller may watch, comma separated, for the tap. */
export function everywhere(): string {
  const mine = myNamespaces()
  return mine.length ? mine.map((ns) => `${ns}/**`).join(', ') : '/**'
}

export function can(role: Role): boolean {
  const me = app.state?.me
  return !!me && rank[me.role] >= rank[role]
}

window.addEventListener('clasp:signed-out', () => {
  if (app.state) app.state.me = null
})

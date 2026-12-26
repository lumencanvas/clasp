// Who is signed in, the theme and the detail level, shared by every page.

import { reactive, watch } from 'vue'
import { api, type ConsoleState, type Role } from './api'

const rank: Record<Role, number> = { viewer: 0, operator: 1, admin: 2 }

function savedTheme(): 'light' | 'dark' {
  const saved = localStorage.getItem('clasp-console-theme')
  if (saved === 'light' || saved === 'dark') return saved
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

export const app = reactive({
  loaded: false,
  state: null as ConsoleState | null,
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

export function can(role: Role): boolean {
  const me = app.state?.me
  return !!me && rank[me.role] >= rank[role]
}

window.addEventListener('clasp:signed-out', () => {
  if (app.state) app.state.me = null
})

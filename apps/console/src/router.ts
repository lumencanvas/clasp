import { createRouter, createWebHistory, type RouteRecordRaw } from 'vue-router'
import { app, loadHost, refresh } from './lib/session'

const routes: RouteRecordRaw[] = [
  { path: '/setup', component: () => import('./views/Setup.vue'), meta: { bare: true } },
  { path: '/login', component: () => import('./views/Login.vue'), meta: { bare: true } },
  { path: '/password', component: () => import('./views/Password.vue'), meta: { bare: true } },
  { path: '/', component: () => import('./views/Overview.vue'), meta: { title: 'Overview' } },
  { path: '/clients', component: () => import('./views/Clients.vue'), meta: { title: 'Clients' } },
  { path: '/addresses', component: () => import('./views/Addresses.vue'), meta: { title: 'Address space' } },
  { path: '/tap', component: () => import('./views/Tap.vue'), meta: { title: 'Signal tap' } },
  { path: '/connect', component: () => import('./views/Connect.vue'), meta: { title: 'Connect something' } },
  { path: '/access', component: () => import('./views/Access.vue'), meta: { title: 'Access' } },
  { path: '/app-rules', component: () => import('./views/AppRules.vue'), meta: { title: 'App rules' } },
  { path: '/automations', component: () => import('./views/Automations.vue'), meta: { title: 'Automations' } },
  { path: '/bridges', component: () => import('./views/Bridges.vue'), meta: { title: 'Bridges' } },
  { path: '/doors', component: () => import('./views/Doors.vue'), meta: { title: 'Ways in' } },
  { path: '/history', component: () => import('./views/History.vue'), meta: { title: 'History' } },
  { path: '/cluster', component: () => import('./views/Cluster.vue'), meta: { title: 'Cluster' } },
  { path: '/federation', component: () => import('./views/Federation.vue'), meta: { title: 'Federation' } },
  { path: '/diagnostics', component: () => import('./views/Diagnostics.vue'), meta: { title: 'Diagnostics' } },
  { path: '/settings', component: () => import('./views/Settings.vue'), meta: { title: 'Settings' } },
  { path: '/people', component: () => import('./views/People.vue'), meta: { title: 'People and audit', role: 'admin' } },
  { path: '/:rest(.*)*', redirect: '/' },
]

export const router = createRouter({ history: createWebHistory(), routes })

router.beforeEach(async (to) => {
  const state = app.loaded && app.state ? app.state : await refresh().catch(() => { app.loaded = true; return null })
  if (!state) return true
  if (state.setup) return to.path === '/setup' ? true : '/setup'
  if (!state.me) return to.path === '/login' ? true : { path: '/login', query: to.path === '/' ? {} : { next: to.fullPath } }
  if (state.me.must_change) return to.path === '/password' ? true : '/password'
  if (to.path === '/setup' || to.path === '/login') return '/'
  if (to.meta.role === 'admin' && state.me.role !== 'admin') return '/'
  if (!app.host) await loadHost()
  return true
})

router.afterEach((to) => {
  document.title = to.meta.title ? `${to.meta.title as string} - CLASP Console` : 'CLASP Console'
})

window.addEventListener('clasp:signed-out', () => {
  if (router.currentRoute.value.path !== '/login') router.push('/login')
})

import { createRouter, createWebHashHistory } from 'vue-router'
import PatchView from './components/patch/PatchView.vue'

const routes = [
  { path: '/', name: 'patch', component: PatchView },
  {
    path: '/pro',
    component: () => import('./components/patch/ProShell.vue'),
    children: [
      { path: '', redirect: '/pro/routes' },
      { path: 'routes', component: () => import('./components/panels/SignalRoutesPanel.vue') },
      { path: 'rules', component: () => import('./components/panels/RulesPanel.vue') },
      { path: 'access', component: () => import('./components/panels/SecurityPanel.vue') },
      { path: 'send', component: () => import('./components/panels/TestPanel.vue') },
      { path: 'monitor', component: () => import('./components/panels/MonitorPanel.vue') },
      { path: 'logs', component: () => import('./components/panels/LogsPanel.vue') },
      { path: 'data', component: () => import('./components/panels/DefraPanel.vue') },
    ],
  },
  // Older bookmarks and links.
  { path: '/flow', redirect: '/' },
  { path: '/routes', redirect: '/pro/routes' },
  { path: '/rules', redirect: '/pro/rules' },
  { path: '/security', redirect: '/pro/access' },
  { path: '/monitor', redirect: '/pro/monitor' },
  { path: '/test', redirect: '/pro/send' },
  { path: '/logs', redirect: '/pro/logs' },
  { path: '/defra', redirect: '/pro/data' },
  { path: '/:rest(.*)*', redirect: '/' },
]

export const router = createRouter({
  history: createWebHashHistory(),
  routes,
})

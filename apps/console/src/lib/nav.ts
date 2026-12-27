// The console's pages, grouped as the sidebar shows them. A page may need an
// action (the person's role) or a capability (something the host turned on).
// A page whose capability is off stays listed in Advanced, where it explains
// how to turn it on; in Simple it is left out.

import { allows, app, has } from './session'

export interface Page {
  to: string
  label: string
  icon: string
  /** Words the search box also matches. */
  words?: string
  action?: string
  capability?: string
}

export interface Group { label: string; pages: Page[] }

export const groups: Group[] = [
  {
    label: 'Now',
    pages: [
      { to: '/', label: 'Overview', icon: 'overview', words: 'health status home' },
      { to: '/clients', label: 'Clients', icon: 'clients', words: 'sessions connections disconnect' },
      { to: '/addresses', label: 'Address space', icon: 'tree', words: 'values params state tree' },
      { to: '/tap', label: 'Signal tap', icon: 'tap', words: 'watch live monitor send', action: 'tap' },
      { to: '/history', label: 'History', icon: 'history', words: 'journal replay past undo restore time who changed', action: 'tap', capability: 'journal' },
      { to: '/connect', label: 'Connect something', icon: 'plug', words: 'snippet sdk quick start device' },
    ],
  },
  {
    label: 'Operate',
    pages: [
      { to: '/access', label: 'Access', icon: 'key', words: 'keys tokens scopes sign in revoke mint', capability: 'auth' },
      { to: '/app-rules', label: 'App rules', icon: 'shield', words: 'app config write rules visibility redact scopes who may try a write permissions owner', capability: 'app_config' },
      { to: '/automations', label: 'Automations', icon: 'flow', words: 'rules patch lenses trigger automation learn', capability: 'rules' },
      { to: '/doors', label: 'Ways in', icon: 'door', words: 'protocols ports listeners doors mqtt osc quic websocket tls reach topic land' },
      { to: '/bridges', label: 'Bridges', icon: 'bridge', words: 'osc artnet sacn dmx mqtt midi serial usb protocol devices', capability: 'bridges' },
      { to: '/diagnostics', label: 'Diagnostics', icon: 'gauge', words: 'health checks problems slow behind dropped refused errors log level warnings metrics prometheus support bundle certificate disk' },
      { to: '/settings', label: 'Settings', icon: 'settings', words: 'configuration flags command line' },
    ],
  },
  {
    label: 'Grow',
    pages: [
      { to: '/cluster', label: 'Cluster', icon: 'cluster', words: 'pods nats scale size capacity servers sizing bus' },
      { to: '/federation', label: 'Federation', icon: 'globe', words: 'sites hub leaf link federate namespaces', capability: 'federation_hub' },
    ],
  },
  {
    label: 'Team',
    pages: [{ to: '/people', label: 'People and audit', icon: 'people', words: 'users roles audit log', action: 'manage_people' }],
  },
]

/** Whether `page` is shown to this person on this host. */
export function shown(page: Page): boolean {
  if (page.action && !allows(page.action)) return false
  if (page.capability && !has(page.capability) && !app.advanced) return false
  return true
}

/** Whether `page` is listed but its capability is off on this host. */
export function off(page: Page): boolean {
  return !!page.capability && !has(page.capability)
}

export const pages = (): Page[] => groups.flatMap((g) => g.pages).filter(shown)

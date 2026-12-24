// Turns the direct links 4.x saved into connections and signal routes, once.
import { convertDirectLinks, type OldDirectLink } from '../lib/direct-links'
import { isUp } from '../lib/choose-router'
import { loadFromStorage, saveToStorage } from './useStorage'
import { useConnections } from './useConnections'
import { useNotifications } from './useNotifications'
import { useRouters } from './useRouters'
import { useRoutes } from './useRoutes'

export async function convertSavedLinks() {
  const links = loadFromStorage<OldDirectLink[]>('bridges', [])
  if (!links.length) return
  const { notify } = useNotifications()
  const { routers } = useRouters()
  const { connections, add: addConnection } = useConnections()
  const { add: addRoute } = useRoutes()

  const router = routers.value.find(isUp) ?? routers.value[0]
  if (!router) {
    notify('Your direct links become signal routes once there is a router: add one and restart the app', 'warning')
    return
  }
  const id = `link-${Date.now()}`
  const converted = convertDirectLinks(links, connections.value as any, id)
  for (const route of converted.routes) addRoute(route)
  saveToStorage('bridges', [])
  for (const [i, c] of converted.connections.entries()) {
    await addConnection({ ...c, id: `${id}-c${i}`, routerId: router.id })
  }
  notify(
    [`Direct links are now signal routes, on router "${router.name}". See the Routes tab.`, ...converted.notes].join(' '),
    'info'
  )
}

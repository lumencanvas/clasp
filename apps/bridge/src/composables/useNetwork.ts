// This computer's addresses on its networks, for "send to this computer"
// help. Wired and Wi-Fi first; loopback and link-local left out.
import { ref } from 'vue'
import { useElectron } from './useElectron'

const lan = ref<string[]>([])
let loaded: Promise<void> | null = null

/** Addresses other computers can reach, best first. */
export function lanAddresses(list: Array<{ address: string; label?: string; internal?: boolean; name?: string }>): string[] {
  const rank = (n = '') => (/^en0$|^eth0$|wi-?fi|wlan/i.test(n) ? 0 : /^en\d|^eth\d/i.test(n) ? 1 : /utun|tun|tap|vbox|vmnet|docker|br-/i.test(n) ? 3 : 2)
  return list
    .filter((i) => i.address && !i.internal && i.address !== '0.0.0.0' && !i.address.startsWith('127.') && !i.address.startsWith('169.254.'))
    .sort((a, b) => rank(a.name) - rank(b.name))
    .map((i) => i.address)
    .filter((a, i, all) => all.indexOf(a) === i)
}

export function useNetwork() {
  function refresh() {
    const { invoke } = useElectron()
    loaded = invoke<Array<{ address: string; label: string; internal?: boolean; name?: string }>>('listNetworkInterfaces')
      .then((list) => {
        lan.value = lanAddresses(list ?? [])
      })
      .catch(() => {})
    return loaded
  }
  if (!loaded) refresh()
  return { lan, refresh }
}

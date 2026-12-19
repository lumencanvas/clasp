import { computed, ref } from 'vue'
import type { Router } from '../lib/types'
import { useElectron } from './useElectron'
import { useRouters } from './useRouters'
import { useConnections } from './useConnections'

const cliOutput = ref('')
const dockerOutput = ref('')

/** Build the commands again; the main process does it, as it starts the bridges. */
async function refresh() {
  const { invoke } = useElectron()
  const { routers } = useRouters()
  const { connections } = useConnections()
  try {
    const result = await invoke<{ cli: string; docker: string }>('exportCommands', {
      // Plain copies, for IPC.
      routers: JSON.parse(JSON.stringify(routers.value)),
      connections: JSON.parse(JSON.stringify(connections.value)),
    })
    cliOutput.value = result?.cli || '# Nothing to export yet'
    dockerOutput.value = result?.docker || '# Nothing to export yet'
  } catch (e: any) {
    cliOutput.value = dockerOutput.value = `# Could not export: ${e.message}`
  }
}

function clientUrl(router: Router): string {
  const address = router.address || 'localhost:7330'
  const url = /^wss?:\/\//.test(address) ? address : `ws://${address}`
  return url.replace('//0.0.0.0', '//localhost')
}

export function useConfigExport() {
  const { routers } = useRouters()
  const router = computed(() => routers.value[0] as Router | undefined)
  const needsToken = computed(() => Boolean(router.value?.token || router.value?.authEnabled))

  const clientJsExample = computed(() => {
    if (!router.value) return '// No router configured'
    const options = needsToken.value ? `, { token: 'YOUR_TOKEN' }` : ''
    return `import { Clasp } from '@clasp-to/core'

const client = new Clasp('${clientUrl(router.value)}'${options})
await client.connect()

client.on('/**', (value, address) => {
  console.log(address, value)
})

client.set('/my/param', 0.5)`
  })

  const clientRustExample = computed(() => {
    if (!router.value) return '// No router configured'
    const token = needsToken.value ? '\n        .token("YOUR_TOKEN")' : ''
    return `use clasp_client::Clasp;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Clasp::builder("${clientUrl(router.value)}")${token}
        .connect()
        .await?;
    client.set("/my/param", 0.5).await?;
    Ok(())
}`
  })

  return { refresh, cliOutput, dockerOutput, clientJsExample, clientRustExample }
}

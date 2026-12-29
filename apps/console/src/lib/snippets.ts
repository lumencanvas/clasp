// The lines to paste for each kind of client, with this relay's address
// filled in. Each kind says how to install, the code, and where its values
// land in the address space.

export interface Target {
  /** WebSocket URL a client connects to. */
  url: string
  /** Host part alone, for MQTT and OSC gear. */
  host: string
  name: string
  token: boolean
  mqtt: { port: number; namespace: string } | null
  osc: { port: number; namespace: string } | null
}

export interface Kind {
  id: string
  title: string
  via: string
  /** Shown instead of lines when the door it needs is off. */
  needs?: (t: Target) => string | null
  install?: (t: Target) => string
  code: (t: Target) => string
  lands: (t: Target) => string
}

const slug = (name: string) => name.trim().toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '') || 'my-thing'

export const kinds: Kind[] = [
  {
    id: 'js',
    title: 'JavaScript or TypeScript',
    via: 'Node, Deno, Bun or a bundler',
    install: () => 'npm install @clasp-to/core',
    code: (t) => `import { ClaspBuilder } from '@clasp-to/core'

const clasp = await new ClaspBuilder('${t.url}')
  .withName('${t.name}')${t.token ? `
  .withToken(process.env.CLASP_TOKEN)` : ''}
  .connect()

clasp.on('/${slug(t.name)}/**', (value, address) => console.log(address, value))
clasp.set('/${slug(t.name)}/hello', 1)`,
    lands: (t) => `/${slug(t.name)}/hello`,
  },
  {
    id: 'python',
    title: 'Python',
    via: 'asyncio',
    install: () => 'pip install clasp-to',
    code: (t) => `import asyncio${t.token ? '\nimport os' : ''}
from clasp import Clasp

async def main():
    clasp = Clasp('${t.url}', name='${t.name}'${t.token ? ", token=os.environ['CLASP_TOKEN']" : ''})
    await clasp.connect()

    @clasp.on('/${slug(t.name)}/**')
    def changed(value, address):
        print(address, value)

    await clasp.set('/${slug(t.name)}/hello', 1)
    await asyncio.Event().wait()

asyncio.run(main())`,
    lands: (t) => `/${slug(t.name)}/hello`,
  },
  {
    id: 'rust',
    title: 'Rust',
    via: 'tokio',
    install: () => 'cargo add clasp-client tokio --features tokio/full',
    code: (t) => `use clasp_client::ClaspBuilder;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let clasp = ClaspBuilder::new("${t.url}")
        .name("${t.name}")${t.token ? `
        .token(&std::env::var("CLASP_TOKEN")?)` : ''}
        .connect()
        .await?;
    clasp.set("/${slug(t.name)}/hello", 1.0).await?;
    Ok(())
}`,
    lands: (t) => `/${slug(t.name)}/hello`,
  },
  {
    id: 'cli',
    title: 'Command line',
    via: 'the clasp CLI',
    install: () => 'cargo install clasp-cli',
    code: (t) => `${t.token ? 'export CLASP_TOKEN=...   # the token for this relay\n' : ''}clasp pub -s ${t.url} /${slug(t.name)}/hello 1
clasp sub -s ${t.url} '/${slug(t.name)}/**'`,
    lands: (t) => `/${slug(t.name)}/hello`,
  },
  {
    id: 'mqtt',
    title: 'MQTT device',
    via: "the relay's MQTT door",
    needs: (t) => (t.mqtt ? null : 'MQTT is off on this relay. Start it with --mqtt-port 1883 and this step fills in.'),
    code: (t) => `# Any MQTT client works. With mosquitto's tools:
mosquitto_pub -h ${t.host} -p ${t.mqtt?.port ?? 1883} -i ${slug(t.name)}${t.token ? ' -u token -P "$CLASP_TOKEN"' : ''} -t ${slug(t.name)}/hello -m 1
mosquitto_sub -h ${t.host} -p ${t.mqtt?.port ?? 1883}${t.token ? ' -u token -P "$CLASP_TOKEN"' : ''} -t '${slug(t.name)}/#'`,
    lands: (t) => `${t.mqtt?.namespace ?? '/mqtt'}/${slug(t.name)}/hello`,
  },
  {
    id: 'osc',
    title: 'OSC app or controller',
    via: "the relay's OSC door",
    needs: (t) => (t.osc ? null : 'OSC is off on this relay. Start it with --osc-port 9000 and this step fills in.'),
    code: (t) => `Send OSC to ${t.host} port ${t.osc?.port ?? 9000} over UDP.
In TouchOSC or Lemur, set that as the host and outgoing port.
A message to /${slug(t.name)}/hello with 1.0 sets the address below.

# Or from a shell, with liblo's tools:
oscsend ${t.host} ${t.osc?.port ?? 9000} /${slug(t.name)}/hello f 1.0`,
    lands: (t) => `${t.osc?.namespace ?? '/osc'}/${slug(t.name)}/hello`,
  },
  {
    id: 'gear',
    title: 'MIDI, DMX or Art-Net gear',
    via: 'a bridge next to the hardware',
    code: (t) => `Run the CLASP Bridge app on the computer the gear is plugged into,
add the device, and give it this relay as its Studio: ${t.url}

# Or without a window, with the clasp CLI:
clasp bridge --bridge-type midi --router ${t.url}${t.token ? ' --token "$CLASP_TOKEN"' : ''}
clasp bridge --bridge-type artnet --router ${t.url}${t.token ? ' --token "$CLASP_TOKEN"' : ''}`,
    lands: () => '/midi/default/ch/0/cc/74 for MIDI CC 74 on channel 1; /artnet/... for Art-Net',
  },
]

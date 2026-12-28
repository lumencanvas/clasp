<script setup lang="ts">
// Add or change one bridge: the protocol, where it listens or connects,
// where it sends, and its options. What it would open is checked by the
// relay as you go, with the same checks a save makes.
import { computed, onMounted, ref, watch } from 'vue'
import { api } from '../lib/api'
import { KEPT, freshId, isKept, reachLines, type Checked, type Devices, type HostedBridge, type OptionInfo, type ProtocolInfo } from '../lib/bridges'
import type { PointConfig } from '../lib/points'
import NodeBrowser from './NodeBrowser.vue'
import PointsEditor from './PointsEditor.vue'

const props = defineProps<{ bridge: HostedBridge; isNew: boolean; protocols: ProtocolInfo[]; taken: string[]; addresses: string[] }>()
const emit = defineEmits<{ save: [bridge: HostedBridge]; cancel: [] }>()

const copy = <T,>(v: T): T => JSON.parse(JSON.stringify(v))
const draft = ref<HostedBridge>({ addr: '', output: '', ...copy(props.bridge) })
if (!draft.value.options) draft.value.options = {}
const options = computed(() => draft.value.options as Record<string, unknown>)

const protocol = computed(() => props.protocols.find((p) => p.name === draft.value.protocol))
// A kept secret is kept only for the protocol, address and output it was
// given for: the relay asks for it again once one of them changes.
const moved = computed(() => {
  const was = props.bridge
  const same = (a?: string | null, b?: string | null) => (a ?? '').trim() === (b ?? '').trim()
  return !props.isNew && (draft.value.protocol !== was.protocol || !same(draft.value.addr, was.addr) || !same(draft.value.output, was.output))
})
const devices = ref<Devices | null>(null)
const reach = ref<Checked | null>(null)
const problem = ref('')
const checking = ref(false)

function pick(name: string) {
  const taken = props.taken
  const wasDefault = !draft.value.id || /^[a-z]+-\d+$/.test(draft.value.id)
  draft.value = { id: wasDefault ? freshId(name, taken) : draft.value.id, label: draft.value.label, protocol: name, addr: '', output: '', options: {} }
}

/** Addresses offered for a bind address: every interface, this machine only, each interface. */
const bindChoices = computed(() => {
  if (protocol.value?.addr_kind !== 'bind') return []
  const port = (protocol.value?.default_addr ?? '').split(':').pop() || ''
  if (!port) return []
  return ['0.0.0.0', '127.0.0.1', ...props.addresses.filter((a) => a !== '127.0.0.1' && !a.includes(':'))].map((a) => `${a}:${port}`)
})

const needsDevices = computed(() => {
  const p = protocol.value
  return !!p && (p.addr_kind === 'serial' || p.addr_kind === 'midi' || (p.takes_output && p.name === 'midi'))
})

async function loadDevices() {
  try {
    devices.value = await api.get<Devices>('/bridge-devices')
  } catch {
    devices.value = { serial_ports: [], midi_inputs: [], midi_outputs: [] }
  }
}
onMounted(() => needsDevices.value && loadDevices())

const usbPorts = computed(() => (devices.value?.serial_ports ?? []).filter((p) => p.usb))
const otherPorts = computed(() => (devices.value?.serial_ports ?? []).filter((p) => !p.usb))
/** A serial bridge with no port picked yet: nothing to check. */
const needsPort = computed(() => protocol.value?.addr_kind === 'serial' && !draft.value.addr?.trim())
watch(needsDevices, (n) => n && !devices.value && loadDevices())

/** The bridge as it would be saved: empty fields left out. */
function cleaned(): HostedBridge {
  const b = copy(draft.value)
  const opts: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(b.options ?? {})) {
    if (v === '' || v === undefined || v === null || (Array.isArray(v) && !v.length)) continue
    opts[k] = v
  }
  const out: HostedBridge = { id: b.id.trim(), protocol: b.protocol }
  if (b.label?.trim()) out.label = b.label.trim()
  if (b.addr?.trim()) out.addr = b.addr.trim()
  if (b.output?.trim() && protocol.value?.takes_output) out.output = b.output.trim()
  if (Object.keys(opts).length) out.options = opts
  if (b.enabled === false) out.enabled = false
  return out
}

let timer: ReturnType<typeof setTimeout> | undefined
watch(
  draft,
  () => {
    clearTimeout(timer)
    timer = setTimeout(check, 400)
  },
  { deep: true, immediate: true },
)

async function check() {
  if (!draft.value.protocol || !draft.value.id) return
  if (needsPort.value) {
    reach.value = null
    problem.value = ''
    return
  }
  checking.value = true
  try {
    reach.value = await api.post<Checked>('/bridge-check', { bridge: cleaned() })
    problem.value = ''
  } catch (e) {
    reach.value = null
    problem.value = (e as Error).message
  } finally {
    checking.value = false
  }
}

function setOption(o: OptionInfo, raw: string) {
  const opts = options.value
  if (raw === '') {
    // An emptied secret field keeps the secret the relay has.
    if (o.secret && isKept(props.bridge.options?.[o.key])) opts[o.key] = KEPT
    else delete opts[o.key]
    return
  }
  if (o.kind === 'number') opts[o.key] = Number.isFinite(Number(raw)) ? Number(raw) : raw
  else if (o.kind === 'flag') opts[o.key] = raw === 'on'
  else if (o.kind === 'list') {
    const parts = raw.split(',').map((s) => s.trim()).filter(Boolean)
    opts[o.key] = parts.every((p) => /^-?\d+$/.test(p)) ? parts.map(Number) : parts
  } else if (o.key === 'auth' || o.kind === 'json') {
    try {
      opts[o.key] = JSON.parse(raw)
    } catch {
      opts[o.key] = raw
    }
  } else opts[o.key] = raw
}

function shown(o: OptionInfo): string {
  const v = options.value[o.key]
  if (v === undefined || v === null || isKept(v)) return ''
  if (o.kind === 'flag') return v ? 'on' : 'off'
  if (Array.isArray(v)) return v.join(', ')
  return typeof v === 'object' ? JSON.stringify(v) : String(v)
}

/** The bridge to look through its device with: its connection, not its
 *  points. Null until it has an address; undefined if it cannot. */
const browseWith = computed<HostedBridge | null | undefined>(() => {
  if (!protocol.value?.browses) return undefined
  // GOOSE can be looked for in a capture file, with no interface.
  const capture = draft.value.protocol === 'iec61850-goose' && typeof options.value.capture === 'string' && options.value.capture.trim()
  if (!draft.value.addr?.trim() && !capture) return null
  const b = cleaned()
  if (b.options) {
    const opts = { ...b.options }
    delete opts.points
    delete opts.points_csv
    b.options = opts
  }
  return b
})

/** Options in the grid; a table of points gets its own editor below. */
const gridOptions = computed(() => (protocol.value?.options ?? []).filter((o) => o.kind !== 'points' && o.kind !== 'file'))
/** Long text, such as a DBC file: pasted, or loaded from a file. */
const fileOptions = computed(() => (protocol.value?.options ?? []).filter((o) => o.kind === 'file'))

async function loadFile(o: OptionInfo, event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  if (file) setOption(o, await file.text())
  input.value = ''
}

function fileText(o: OptionInfo): string {
  const text = options.value[o.key]
  return typeof text === 'string' ? text : ''
}

/** How much a file option holds, in a few words. */
function fileSaid(o: OptionInfo): string {
  const text = options.value[o.key]
  if (typeof text !== 'string' || !text.trim()) return 'Nothing yet.'
  const lines = text.split('\n').length
  const messages = (text.match(/^BO_ /gm) ?? []).length
  const signals = (text.match(/^\s+SG_ /gm) ?? []).length
  if (o.key === 'scl') {
    const ieds = (text.match(/<IED\b/g) ?? []).length
    const sets = (text.match(/<DataSet\b/g) ?? []).length
    const gcbs = (text.match(/<GSEControl\b/g) ?? []).length
    const goose = gcbs ? `, ${gcbs} GOOSE control block${gcbs === 1 ? '' : 's'}` : ''
    return `${ieds} IED${ieds === 1 ? '' : 's'}, ${sets} data set${sets === 1 ? '' : 's'}${goose}, ${lines} lines.`
  }
  return o.key === 'dbc' ? `${messages} messages, ${signals} signals, ${lines} lines.` : `${lines} lines.`
}
const pointOptions = computed(() => (protocol.value?.options ?? []).filter((o) => o.kind === 'points'))
/** A gateway that browses but has no points (OPC UA PubSub) listens instead. */
const listens = computed(() => browseWith.value !== undefined && !pointOptions.value.length)
const listening = ref(false)
/** Poll groups named in the options, for the points table. */
const groupNames = computed(() => {
  const g = options.value.groups
  return g && typeof g === 'object' && !Array.isArray(g) ? Object.keys(g as object).filter((k) => k !== 'default') : []
})
const addrLabel = computed(() => {
  const kind = protocol.value?.addr_kind
  if (protocol.value?.name === 'iec61850-goose') return 'Network interface'
  return kind === 'bind' ? 'Listen on' : kind === 'broker' ? 'Broker' : kind === 'url' ? 'Server URL' : kind === 'device' ? 'Device' : kind === 'serial' ? 'Serial port' : 'MIDI input'
})

/** An OPC UA server that lets anyone who reaches it write the params. */
const openWrites = computed(() => {
  if (draft.value.protocol !== 'opcua-server' || options.value.writes !== true || options.value.username) return false
  const host = (draft.value.addr?.trim() || protocol.value?.default_addr || '').replace(/:\d+$/, '').replace(/^\[|\]$/g, '')
  return !['127.0.0.1', 'localhost', '::1'].includes(host)
})

const idTaken = computed(() => props.isNew && props.taken.includes(draft.value.id.trim()))
const lines = computed(() => (reach.value ? reachLines(reach.value) : []))

function submit() {
  if (idTaken.value) return
  emit('save', cleaned())
}
</script>

<template>
  <form class="card stack" style="gap: 14px" @submit.prevent="submit">
    <span class="lbl">{{ isNew ? 'New bridge' : `Change ${bridge.id}` }}</span>

    <div v-if="isNew" class="stack" style="gap: 6px">
      <span class="dim" style="font-size: 12px">Protocol</span>
      <div class="row" style="gap: 6px; flex-wrap: wrap">
        <button v-for="p in protocols" :key="p.name" type="button" class="btn sm" :aria-pressed="draft.protocol === p.name" :class="{ p: draft.protocol === p.name }" @click="pick(p.name)">{{ p.title }}</button>
      </div>
    </div>
    <p v-else class="dim m" style="margin: 0">{{ protocol?.title ?? draft.protocol }}</p>

    <template v-if="protocol">
      <div class="grid">
        <label class="stack" style="gap: 4px">
          <span class="dim" style="font-size: 12px">Id</span>
          <input v-model="draft.id" class="in m" required :readonly="!isNew" pattern="[a-z0-9_\-]{1,40}" title="1 to 40 of a-z, 0-9, - and _" spellcheck="false" />
          <span v-if="idTaken" class="error" style="font-size: 12px">There is already a bridge {{ draft.id }}.</span>
        </label>
        <label class="stack" style="gap: 4px">
          <span class="dim" style="font-size: 12px">What it is for</span>
          <input v-model="draft.label" class="in" maxlength="80" placeholder="Lighting desk" />
        </label>
      </div>

      <label class="stack" style="gap: 4px">
        <span class="dim" style="font-size: 12px">
          {{ addrLabel }}
        </span>
        <template v-if="protocol.addr_kind === 'serial'">
          <div class="row" style="gap: 6px">
            <select v-model="draft.addr" class="in m" style="flex: 1" aria-label="Serial port">
              <option value="" disabled>Pick the port the interface is on</option>
              <optgroup v-if="usbPorts.length" label="USB">
                <option v-for="d in usbPorts" :key="d.path" :value="d.path">{{ d.path }}: {{ d.usb }}</option>
              </optgroup>
              <optgroup v-if="otherPorts.length" label="Other ports">
                <option v-for="d in otherPorts" :key="d.path" :value="d.path">{{ d.path }}</option>
              </optgroup>
              <option v-if="draft.addr && devices && !devices.serial_ports.some((d) => d.path === draft.addr)" :value="draft.addr">{{ draft.addr }} (not found now)</option>
            </select>
            <button type="button" class="btn sm" @click="loadDevices">Look again</button>
          </div>
          <span v-if="devices && !usbPorts.length" class="dim" style="font-size: 12px">No USB serial port found on this machine. Plug the interface in and look again, or type its path below.</span>
          <input v-model="draft.addr" class="in m" :placeholder="protocol.name === 'can' || protocol.name === 'j1939' || protocol.name === 'canopen' ? '/dev/ttyACM0, can0 or tcp://10.0.0.5:4001' : protocol.name === 'mbus' ? '/dev/ttyUSB0 or tcp://10.0.0.5:10001' : '/dev/ttyUSB0'" spellcheck="false" aria-label="Serial port path" />
          <span v-if="protocol.name === 'j1939'" class="dim" style="font-size: 12px">An slcan adapter's serial port, set to the bit rate below (250 kbit/s unless the vehicle is J1939-14 at 500); a SocketCAN interface such as can0 on Linux; or tcp://host:port for an adapter behind a serial server. A J1939 DBC file gives the signals; without one, the gateway still reads every node's trouble codes (DM1). Requests and writes go from address 249 unless told: pick one no node uses.</span>
          <span v-if="protocol.name === 'canopen'" class="dim" style="font-size: 12px">An slcan adapter's serial port, set to the bit rate below (125 kbit/s unless told, as most CANopen devices ship); a SocketCAN interface such as can0 on Linux; or tcp://host:port for an adapter behind a serial server. The bridge is the network's SDO client: if a PLC already reads the nodes over SDO, the two can collide. Turn on start only when nothing else is the NMT master, and sync only when nothing else sends SYNC.</span>
          <span v-if="protocol.name === 'mbus'" class="dim" style="font-size: 12px">An M-Bus level converter's serial port (8 data bits, even parity, set by the gateway), or tcp://host:port for an M-Bus gateway or serial server, ser2net and the like. One master to a bus: while this bridge runs, other software cannot read it, and Browse needs it stopped. Meters are read every minute unless told; a battery meter allows only so many reads a day.</span>
          <span v-if="protocol.name === 'can'" class="dim" style="font-size: 12px">An slcan adapter's serial port (CANable, USBtin, CANUSB and the like), set to the bit rate below; a SocketCAN interface such as can0 on Linux, whose bit rate is set with ip link; or tcp://host:port for an adapter behind a serial server such as ser2net. Give the bus's DBC file below: every signal in it becomes a point.</span>
        </template>
        <template v-else-if="protocol.addr_kind === 'midi'">
          <div class="row" style="gap: 6px">
            <select v-model="draft.addr" class="in m" style="flex: 1" aria-label="MIDI input">
              <option value="">The first MIDI port</option>
              <option v-for="d in devices?.midi_inputs" :key="d" :value="d">{{ d }}</option>
              <option v-if="draft.addr && devices && !devices.midi_inputs.includes(draft.addr)" :value="draft.addr">{{ draft.addr }} (not found now)</option>
            </select>
            <button type="button" class="btn sm" @click="loadDevices">Look again</button>
          </div>
          <span v-if="devices && !devices.midi_inputs.length" class="dim" style="font-size: 12px">No MIDI input found on this machine. Plug it in and look again.</span>
        </template>
        <template v-else>
          <input v-model="draft.addr" class="in m" :placeholder="protocol.name === 'iec61850-goose' ? 'eth0' : protocol.default_addr ?? (protocol.addr_kind === 'device' ? '10.0.0.5' : protocol.name === 'opcua' ? 'opc.tcp://10.0.0.5:4840' : protocol.name === 'mtconnect' ? 'http://10.0.0.20:5000' : '')" spellcheck="false" :list="bindChoices.length ? `binds-${protocol.name}` : undefined" />
          <datalist v-if="bindChoices.length" :id="`binds-${protocol.name}`"><option v-for="b in bindChoices" :key="b" :value="b" /></datalist>
          <span v-if="protocol.addr_kind === 'bind'" class="dim" style="font-size: 12px">0.0.0.0 takes packets from the whole network; 127.0.0.1 from this machine only. Left empty: {{ protocol.default_addr }}.</span>
          <span v-if="protocol.addr_kind === 'device' && protocol.name !== 'iec61850-goose'" class="dim" style="font-size: 12px">The device's host or IP address, with :port if it is not the protocol's own (502 for Modbus, 102 for S7, 9600 for FINS, 3671 for KNX, 2404 for IEC 104, 44818 for EtherNet/IP, 48898 for ADS). MELSEC has no standard port: give the one its Ethernet settings open for MC protocol, such as :5000.</span>
          <span v-if="protocol.name === 'bacnet'" class="dim" style="font-size: 12px">The device's IPv4 address, port 47808 unless given. Devices on MS/TP behind a BACnet router are not reached yet. Writes go at priority 16 unless set below; writing null gives the priority back.</span>
          <span v-if="protocol.name === 'logix'" class="dim" style="font-size: 12px">The controller's own Ethernet port, or an EtherNet/IP module in its chassis (a 1756-EN2T) with the controller's slot below. A tag takes writes only if its External Access is Read/Write.</span>
          <span v-if="protocol.name === 'ads'" class="dim" style="font-size: 12px">The PLC's TwinCAT computer. The PLC needs a route for this one, made in TwinCAT XAE (SYSTEM, Routes) or from the TwinCAT tray icon: this computer's AMS NetId (its address and .1.1 unless set below) at its address. TwinCAT takes one ADS connection from a computer, so another ADS program here, such as XAE online, takes it from this gateway.</span>
          <span v-if="protocol.name === 's7'" class="dim" style="font-size: 12px">An S7-1200 or S7-1500 must permit PUT/GET communication in its protection settings, and each data block read must have optimized block access turned off.</span>
          <span v-if="protocol.name === 'melsec'" class="dim" style="font-size: 12px">In GX Works, open a port for SLMP (MC protocol) in the Ethernet settings, with the same code (binary or ASCII) as here; on a Q or L CPU, also enable online change for writes.</span>
          <span v-if="protocol.name === 'fins'" class="dim" style="font-size: 12px">Over UDP the PLC's FINS node is the last number of its IP address unless given below; a frame to the wrong node goes unanswered. FINS/TCP must be turned on for the port, and then hands out node numbers itself.</span>
          <span v-if="protocol.name === 'opcua'" class="dim" style="font-size: 12px">The server's endpoint, with its path if it has one. opc.tcp:// and port 4840 are added when left out.</span>
          <span v-if="protocol.name === 'sparkplug'" class="dim" style="font-size: 12px">The MQTT broker the edge nodes publish to: host or host:port (1883), mqtts://host for TLS. Nodes already running are asked to rebirth, so their metrics arrive within a few seconds.</span>
          <span v-if="protocol.name === 'opcua-server'" class="dim" style="font-size: 12px">SCADA and HMI clients connect to opc.tcp:// at this address. Every param under the namespace is a variable, with a gateway's quality as its status. On 0.0.0.0 its endpoints carry this computer's name: set endpoint host below if clients know it by another.</span>
          <span v-if="protocol.name === 'sparkplug-edge'" class="dim" style="font-size: 12px">The MQTT broker the SCADA host listens to: host or host:port (1883), mqtts://host for TLS. Every param under the namespace goes out as a metric of this one edge node.</span>
          <span v-if="protocol.name === 'zigbee2mqtt'" class="dim" style="font-size: 12px">The MQTT broker Zigbee2MQTT publishes to: host or host:port (1883), mqtts://host for TLS. Devices and groups, with their types, units and ranges, come from its device list; a button's action is an event. Mains powered devices not heard from are asked for their state once.</span>
          <span v-if="protocol.name === 'zwave-js-ui'" class="dim" style="font-size: 12px">The MQTT broker Z-Wave JS UI's gateway publishes to, as its MQTT settings say. Nodes and their values come from its MQTT API, with ValueID or named topics; a write goes through the API, whose answer says whether the node took it.</span>
          <span v-if="protocol.name === 'chirpstack'" class="dim" style="font-size: 12px">The MQTT broker ChirpStack's MQTT integration publishes to, sending JSON (its default). Each uplink's decoded fields, from the device profile's codec, become points beside the radio's view under lorawan/.</span>
          <span v-if="protocol.name === 'knx'" class="dim" style="font-size: 12px">The KNX IP interface's address, port 3671 unless given; over TCP if the interface offers it (newer ones do), which notices a lost link at once. For routing, this computer's network address on the KNX IP router's network, or empty for the default. An interface takes only a few tunnels: close ETS's if it says none is free.</span>
          <span v-if="protocol.name === 'iec104'" class="dim" style="font-size: 12px">The outstation's (RTU's or gateway's) address, port 2404 unless given. Its common address, if not 1, goes under common address below. The station is asked for all its values once connected and then sends changes by itself; counters are read when connected, and every so often if asked. Most stations accept only masters they are set up for: ask for this computer's address to be added.</span>
          <span v-if="protocol.name === 'iec61850'" class="dim" style="font-size: 12px">The IED's address, port 102 unless given. Browse it for its logical devices, nodes and report control blocks. Name report control blocks under reports to have their data sets' points sent on change (a buffered one, BR, keeps what happened while the gateway was away); the rest are read every interval. A report control block is taken by one client at a time: pick one no SCADA master uses. Controls are checked against the bay's local or remote switch with origin below.</span>
          <span v-if="protocol.name === 'iec61850-goose'" class="dim" style="font-size: 12px">The network interface the station bus reaches this machine on, such as eth0: a port the IEDs' VLAN is on, or one the switch mirrors it to. Listening to Ethernet takes root or CAP_NET_RAW for the relay. Or leave it empty and give a capture file (pcap) to play below, to try the points away from the substation. GOOSE is listened to, never sent: a trip or a breaker's position comes within milliseconds, and a stream that goes silent past its time allowed to live makes its points bad.</span>
          <span v-if="protocol.name === 'opcua-pubsub'" class="dim" style="font-size: 12px">Where the publishers send: a UDP multicast group such as opc.udp://239.0.0.1:4840 (joined on every interface unless one is given below), a unicast address of this machine such as opc.udp://0.0.0.0:4840, or a broker, mqtt://host or mqtts://host, for UADP or JSON on the topics below. Every data set heard comes in, named by its metadata: over UDP the gateway asks a publisher for it; a publisher that sends none can have it given under datasets. Read only.</span>
          <span v-if="protocol.name === 'mtconnect'" class="dim" style="font-size: 12px">The MTConnect agent's URL, such as http://10.0.0.20:5000 (http:// and port 5000 are added when left out), the one whose /probe page shows XML. Every machine it has comes in with each data item learned; a path after the host reads one device. Read only.</span>
          <span v-if="protocol.name === 'ttn'" class="dim" style="font-size: 12px">The cluster's MQTT server, such as mqtts://eu1.cloud.thethings.network (nam1 or au1 elsewhere). The username is the application's (my-app@ttn) and the password an API key from its MQTT integration page.</span>
        </template>
      </label>

      <label v-if="protocol.takes_output" class="stack" style="gap: 4px">
        <span class="dim" style="font-size: 12px">{{ protocol.name === 'midi' ? 'MIDI output' : 'Send to' }}</span>
        <select v-if="protocol.name === 'midi'" v-model="draft.output" class="in m">
          <option value="">Nowhere: input only</option>
          <option v-for="d in devices?.midi_outputs" :key="d" :value="d">{{ d }}</option>
        </select>
        <input v-else v-model="draft.output" class="in m" :placeholder="protocol.name === 'artnet' ? '10.0.0.40:6454' : '10.0.0.20:8000'" spellcheck="false" />
        <span class="dim" style="font-size: 12px">Where what the router has under its namespace goes out. Left empty, it only receives.</span>
      </label>

      <div class="grid">
        <label v-for="o in gridOptions" :key="o.key" class="stack" style="gap: 4px">
          <span class="dim" style="font-size: 12px">{{ o.key.replace(/_/g, ' ') }}</span>
          <select v-if="o.kind === 'choice' || o.kind === 'flag'" class="in m" :value="shown(o)" @change="setOption(o, ($event.target as HTMLSelectElement).value)">
            <option value="">default</option>
            <option v-for="c in o.kind === 'flag' ? ['on', 'off'] : o.choices" :key="c" :value="c">{{ c }}</option>
          </select>
          <template v-else-if="o.secret">
            <input class="in m" type="password" autocomplete="new-password" :value="typeof options[o.key] === 'string' ? options[o.key] : ''" :placeholder="isKept(options[o.key]) ? (moved ? 'type it again: the bridge points elsewhere now' : 'kept: type to replace it') : 'not set'" @input="setOption(o, ($event.target as HTMLInputElement).value)" />
            <button v-if="options[o.key] !== undefined" type="button" class="btn sm" style="align-self: flex-start" @click="delete options[o.key]">Remove it</button>
          </template>
          <input v-else class="in m" :value="shown(o)" :inputmode="o.kind === 'number' ? 'numeric' : undefined" :placeholder="o.key === 'namespace' ? protocol.namespace : o.kind === 'list' ? 'a, b' : o.kind === 'json' ? '{}' : ''" spellcheck="false" @change="setOption(o, ($event.target as HTMLInputElement).value)" />
          <span class="dim" style="font-size: 11px">{{ o.help }}</span>
        </label>
      </div>
      <p v-if="pointOptions.length && options.writes === true" class="warnline" style="margin: 0; font-size: 12px">Writes reach the device: a point marked write or readwrite takes what a client sets, within its range. Leave this off to only read.</p>

      <p v-if="openWrites" class="warnline" style="margin: 0; font-size: 12px">Any OPC UA client that reaches this port may write every param under the namespace, signed in as nobody. Set a username and password (with security encrypt), or listen on 127.0.0.1 only.</p>

      <div v-for="o in fileOptions" :key="o.key" class="stack" style="gap: 4px">
        <div class="row" style="gap: 8px; align-items: baseline">
          <span class="dim" style="font-size: 12px">{{ o.key === 'dbc' ? 'DBC file' : o.key === 'scl' ? 'SCL file' : o.key.replace(/_/g, ' ') }}</span>
          <label class="btn sm">Load a file<input type="file" :accept="o.key === 'dbc' ? '.dbc,.txt' : o.key === 'scl' ? '.icd,.cid,.iid,.scd,.xml' : undefined" style="display: none" @change="loadFile(o, $event)" /></label>
          <button v-if="options[o.key] !== undefined" type="button" class="btn sm" @click="delete options[o.key]">Remove it</button>
          <span class="dim" style="font-size: 12px">{{ fileSaid(o) }}</span>
        </div>
        <textarea class="in m" rows="5" spellcheck="false" :value="fileText(o)" :placeholder="o.key === 'dbc' ? 'BO_ 256 EngineData: 8 ECU ...' : o.key === 'scl' ? '<SCL ...><IED name=&quot;BAY1&quot;> ...' : ''" @change="setOption(o, ($event.target as HTMLTextAreaElement).value)" />
        <span class="dim" style="font-size: 11px">{{ o.help }}</span>
      </div>

      <div v-if="listens" class="stack" style="gap: 6px">
        <div class="row" style="gap: 8px; align-items: center; flex-wrap: wrap">
          <button type="button" class="btn sm" :disabled="!browseWith" :aria-expanded="listening" @click="listening = !listening">Listen for publishers</button>
          <span class="dim" style="font-size: 12px">{{ browseWith ? 'Hears what is sent here for a few seconds (browse ms), with the settings as they are above, before anything is saved.' : 'Give the address first.' }}</span>
        </div>
        <NodeBrowser v-if="listening && browseWith" :bridge="browseWith" :have="[]" device="publishers" :pick="false" @close="listening = false" />
      </div>

      <PointsEditor v-for="o in pointOptions" :key="o.key" :model-value="options[o.key] as PointConfig[] | undefined" :problem="problem" :groups="groupNames" :protocol="protocol.name" :browse="browseWith" @update:model-value="options[o.key] = $event" />

      <div class="stack" style="gap: 4px" aria-live="polite">
        <span class="lbl">What it opens</span>
        <p v-if="problem" class="error" style="margin: 0">{{ problem }}</p>
        <template v-else-if="reach">
          <span v-for="l in lines" :key="l" class="m" style="font-size: 12px">{{ l }}</span>
          <span v-if="reach.taken" class="warnline" style="font-size: 12px">{{ reach.taken }}. If saved, it starts once the address is free.</span>
          <span v-if="reach.clients_write" class="row warnline" style="gap: 6px; font-size: 12px">Its clients write to the router as this bridge, under its namespace{{ reach.every_interface ? ', from anywhere on the network' : '' }}.</span>
        </template>
        <span v-else-if="needsPort" class="dim" style="font-size: 12px">Pick the port the interface is on.</span>
        <span v-else-if="checking" class="dim" style="font-size: 12px">Checking...</span>
      </div>

      <label class="row" style="gap: 6px; font-size: 13px"><input type="checkbox" :checked="draft.enabled !== false" @change="draft.enabled = ($event.target as HTMLInputElement).checked" /> Run it</label>
    </template>

    <div class="row" style="gap: 8px">
      <button class="btn p" type="submit" :disabled="!protocol || !!problem || idTaken || needsPort">{{ isNew ? 'Add bridge' : 'Save' }}</button>
      <button class="btn" type="button" @click="emit('cancel')">Cancel</button>
    </div>
  </form>
</template>

<style scoped>
.warnline { color: var(--warn, inherit); }
</style>

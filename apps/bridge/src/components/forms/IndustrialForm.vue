<script setup lang="ts">
// An industrial device: a Siemens S7 or Allen-Bradley PLC, a Modbus or
// BACnet device, an OPC UA server, OPC UA PubSub publishers, a substation's GOOSE, or a broker that Sparkplug B, Zigbee2MQTT,
// Z-Wave JS UI or a LoRaWAN server publishes to. Where it is, the few
// settings its protocol needs, how often it is read, whether cables may
// write to it, and its points. The rest of the gateway's options (see
// clasp-bridge-host's protocols.rs) are under More settings, by the
// gateway's names.
import { computed, onMounted, ref } from 'vue'
import type { Connection, Protocol } from '../../lib/types'
import { namespaceOf } from '../../lib/signal-address'
import type { PointConfig } from '../../lib/points'
import { LEARNS, deviceNoun, hasPoints } from '../../lib/industrial'
import { useDevices } from '../../composables/useDevices'
import { dbcPoints, j1939DbcPoints, mergeDbcPoints } from '../../lib/dbc'
import CollapsibleSection from '../shared/CollapsibleSection.vue'
import PointsTable from './PointsTable.vue'
import CanopenSettings from './CanopenSettings.vue'
import PubSubSettings from './PubSubSettings.vue'
import Iec61850Settings from './Iec61850Settings.vue'
import GooseSettings from './GooseSettings.vue'

const props = defineProps<{ modelValue: Connection }>()
const emit = defineEmits<{ 'update:modelValue': [value: Connection] }>()

const protocol = computed(() => String(props.modelValue.protocol || props.modelValue.type))
const noun = computed(() => deviceNoun(protocol.value))
const serial = computed(() => protocol.value === 'modbus-rtu')
/** A CAN bus, and how it is reached: an slcan adapter on a serial port, SocketCAN, or an adapter behind a TCP serial server. */
const can = computed(() => protocol.value === 'can' || protocol.value === 'j1939')
const j1939 = computed(() => protocol.value === 'j1939')
const canVia = computed<string>(() => props.modelValue.canVia ?? 'serial')
/** A CANopen network: reached as a CAN bus is, its nodes read with SDO and PDOs. */
const canopen = computed(() => protocol.value === 'canopen')
const canBus = computed(() => can.value || canopen.value)
/** An M-Bus, through a level converter on a serial port or a gateway on TCP; its meters are only read. */
const mbus = computed(() => protocol.value === 'mbus')
const mbusVia = computed<string>(() => props.modelValue.mbusVia ?? 'serial')
const onSerial = computed(() => serial.value || (canBus.value && canVia.value === 'serial') || (mbus.value && mbusVia.value === 'serial'))
const CAN_RATES = [10, 20, 50, 100, 125, 250, 500, 800, 1000]
const modbus = computed(() => protocol.value === 'modbus' || serial.value)
const device = computed<Record<string, unknown>>(() => props.modelValue.device ?? {})

const PORTS: Record<string, number> = {
  modbus: 502, s7: 102, melsec: 5000, fins: 9600, knx: 3671, iec104: 2404, iec61850: 102, logix: 44818, ads: 48898, bacnet: 47808,
  sparkplug: 1883, zigbee2mqtt: 1883, 'zwave-js-ui': 1883, chirpstack: 1883, mtconnect: 5000,
}
/** On a broker: a Sparkplug host or one of the MQTT profiles. */
const broker = computed(() => LEARNS.includes(protocol.value) && protocol.value !== 'mtconnect')
const mtconnect = computed(() => protocol.value === 'mtconnect')
/** OPC UA PubSub: heard on UDP or a broker; the broker's login is the form's. */
const pubsub = computed(() => protocol.value === 'opcua-pubsub')
const pubsubBroker = computed(() => pubsub.value && props.modelValue.pubsubVia === 'broker')
/** IEC 61850 GOOSE: heard on a network interface, or played from a capture file; only read. */
const goose = computed(() => protocol.value === 'iec61850-goose')
/** The device sends by itself (KNX, IEC 104, CAN, GOOSE): nothing is read on a schedule. */
const pushes = computed(() => protocol.value === 'knx' || protocol.value === 'iec104' || can.value || goose.value)
const lorawan = computed(() => protocol.value === 'chirpstack' || protocol.value === 'ttn')
const ttn = computed(() => protocol.value === 'ttn')
/** The Things Network's clusters, by where the application is. */
const CLUSTERS = ['eu1', 'nam1', 'au1'].map((c) => `mqtts://${c}.cloud.thethings.network`)

function update(field: string, value: any) {
  emit('update:modelValue', { ...props.modelValue, [field]: value })
}

function patch(change: Partial<Connection>) {
  emit('update:modelValue', { ...props.modelValue, ...change })
}

/** Set one of the gateway's own options, leaving it out when emptied. */
function setDevice(key: string, raw: string | number | boolean | undefined, numeric = false) {
  const next = { ...device.value }
  // A password is kept as typed: spaces may be part of it.
  const text = typeof raw === 'string' && key !== 'password' ? raw.trim() : raw
  if (text === '' || text === undefined) delete next[key]
  else next[key] = numeric && Number.isFinite(Number(text)) ? Number(text) : text
  update('device', next)
}

/** The devices option as typed: names with commas between. */
const machines = computed(() => {
  const d = device.value.devices
  return Array.isArray(d) ? d.join(', ') : typeof d === 'string' ? d : ''
})
function setMachines(text: string) {
  const names = text.split(',').map((n) => n.trim()).filter(Boolean)
  const next = { ...device.value }
  if (names.length) next.devices = names
  else delete next.devices
  update('device', next)
}

const shown = (key: string) => (device.value[key] === undefined ? '' : String(device.value[key]))

/** Modbus on the network or on a serial line: two gateways under one name. */
function connectBy(how: 'network' | 'serial') {
  const next = how === 'serial' ? 'modbus-rtu' : 'modbus'
  emit('update:modelValue', { ...props.modelValue, protocol: next, type: next })
}

const addressLabel = computed(() => {
  switch (protocol.value) {
    case 'opcua': return "The server's URL"
    case 'ttn': return "The cluster's MQTT server"
    case 'mtconnect': return "The agent's address"
    case 'can':
    case 'j1939':
    case 'canopen':
      return canVia.value === 'socketcan' ? 'The interface' : "The serial server's address"
    case 'mbus': return "The gateway's address"
    case 'knx': return device.value.connection === 'routing' ? "This computer's address on that network (optional)" : "The interface's address"
    default: return broker.value ? "The broker's address" : `The ${noun.value}'s address`
  }
})
const addressExample = computed(() =>
  canBus.value && canVia.value === 'socketcan' ? 'can0' : protocol.value === 'opcua' ? 'opc.tcp://10.0.0.7:4840' : mtconnect.value ? 'http://10.0.0.20' : ttn.value ? CLUSTERS[0] : broker.value ? 'localhost' : '10.0.0.7',
)

/** Each profile's own words on its broker. */
const brokerSaid = computed(() => {
  switch (protocol.value) {
    case 'zigbee2mqtt': return "As Zigbee2MQTT's configuration says under mqtt. Its devices and groups arrive from its device list, each by its friendly name; keep the ones you want as jacks by listening."
    case 'zwave-js-ui': return "As Z-Wave JS UI's MQTT settings say. Its nodes and values arrive through its MQTT API, by location and name."
    case 'chirpstack': return "The broker of ChirpStack's MQTT integration, sending JSON. Each device's decoded fields arrive with its next uplink, under application/device."
    case 'mtconnect': return "The agent the machine's builder ships, or MTConnect's own in front of an adapter: the one whose /probe page shows XML in a browser. Every machine it has comes in, each data item at its name, with conditions as level, code and text."
    case 'ttn': return 'The cluster your application is on: eu1, nam1 or au1, or your own deployment. TLS on 8883 unless the address says another port.'
    default: return ''
  }
})

const { listSerialPorts } = useDevices()
const serialPorts = ref<Array<{ path: string; name: string }>>([])
onMounted(async () => {
  try {
    serialPorts.value = (await listSerialPorts()) ?? []
  } catch {
    // No serial ports to offer: the path can still be typed.
  }
})

const writesSaid = computed(() => {
  switch (protocol.value) {
    case 'sparkplug': return 'Values sent to it go to the edge nodes as commands. Off: it is only read.'
    case 'zigbee2mqtt': return "Values sent to a device's settable points, such as state or brightness, go to Zigbee2MQTT. Off: nothing is ever set."
    case 'zwave-js-ui': return "Values sent to a node's writable values go through Z-Wave JS UI, which says whether the node took each. Off: nothing is ever written."
    case 'canopen': return "A value sent to a readwrite object goes to its node as an SDO download, and one sent to a node's state as an NMT command. Off: nothing is ever written."
    case 'chirpstack':
    case 'ttn':
      return "A value sent to a device's lorawan/downlink is queued as its next downlink: bytes, hex, or a port and data. Off: nothing is sent."
    default: return `Points you make readwrite take values from cables and go to the ${noun.value}. Off: nothing is ever written to it.`
  }
})

/** A DBC file, loaded: kept for the gateway, and its signals as the points. */
async function loadDbc(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  dbcProblem.value = ''
  const text = await file.text()
  try {
    const current = props.modelValue.points ?? []
    const points = j1939.value ? j1939DbcPoints(text, current) : mergeDbcPoints(current, dbcPoints(text))
    emit('update:modelValue', { ...props.modelValue, device: { ...device.value, dbc: text }, points })
    dbcName.value = file.name
  } catch (e) {
    dbcProblem.value = e instanceof Error ? e.message : String(e)
  }
}
const dbcName = ref('')
const dbcProblem = ref('')
const dbcSaid = computed(() => {
  const text = device.value.dbc
  if (typeof text !== 'string' || !text.trim()) {
    return j1939.value
      ? "None yet: load the vehicle's J1939 DBC file. Without one, every node's trouble codes (DM1) still come, and DM2, VIN and nodes if listed."
      : "None yet: load the bus's DBC file, or write the signals out in the points below."
  }
  const messages = (text.match(/^BO_ /gm) ?? []).length
  const signals = (text.match(/^\s+SG_ /gm) ?? []).length
  return `${dbcName.value ? dbcName.value + ': ' : ''}${messages} messages, ${signals} signals.`
})

/** How each way onto a KNX bus behaves. */
const knxSaid = computed(() => {
  switch (device.value.connection) {
    case 'tcp': return 'Newer interfaces take tunnels over TCP, which notices a lost link at once. An interface takes only a few tunnels: close one in ETS if it says none is free.'
    case 'routing': return "Every telegram on the KNX IP routers' multicast group. Leave the address empty, or give this computer's address on that network. Writes go out as the individual address under More settings."
    default: return 'The interface gives this gateway its own address on the bus. A lost link is noticed by the heartbeat, within two minutes; a write notices sooner. An interface takes only a few tunnels: close one in ETS if it says none is free.'
  }
})

/** Whether Zigbee2MQTT's devices are asked for their state at the start (on unless turned off). */
const readOnStart = computed(() => device.value.read_on_start !== false)
</script>

<template>
  <div class="protocol-form">
    <div v-if="modbus" class="form-group">
      <label class="form-label">Connected by</label>
      <div class="pb-seg" role="radiogroup" aria-label="Connected by">
        <button type="button" role="radio" :class="{ on: !serial }" :aria-checked="!serial" @click="connectBy('network')">The network</button>
        <button type="button" role="radio" :class="{ on: serial }" :aria-checked="serial" @click="connectBy('serial')">A serial line (RTU)</button>
      </div>
    </div>

    <div v-if="canBus" class="form-group">
      <label class="form-label">Through</label>
      <div class="pb-seg" role="radiogroup" aria-label="Through">
        <button type="button" role="radio" :class="{ on: canVia === 'serial' }" :aria-checked="canVia === 'serial'" @click="update('canVia', undefined)">A USB or serial adapter</button>
        <button type="button" role="radio" :class="{ on: canVia === 'socketcan' }" :aria-checked="canVia === 'socketcan'" @click="update('canVia', 'socketcan')">SocketCAN (Linux)</button>
        <button type="button" role="radio" :class="{ on: canVia === 'tcp' }" :aria-checked="canVia === 'tcp'" @click="update('canVia', 'tcp')">A serial server</button>
      </div>
      <p class="form-hint">{{ canVia === 'socketcan' ? 'A CAN interface Linux already has up, such as can0; its bit rate is set with ip link.' : canVia === 'tcp' ? 'An slcan adapter on a serial server such as ser2net, in raw TCP mode.' : 'An slcan adapter: CANable, USBtin, CANUSB and the like. It is set to the bit rate below.' }}</p>
    </div>

    <div v-if="mbus" class="form-group">
      <label class="form-label">Through</label>
      <div class="pb-seg" role="radiogroup" aria-label="Through">
        <button type="button" role="radio" :class="{ on: mbusVia === 'serial' }" :aria-checked="mbusVia === 'serial'" @click="update('mbusVia', undefined)">A level converter</button>
        <button type="button" role="radio" :class="{ on: mbusVia === 'tcp' }" :aria-checked="mbusVia === 'tcp'" @click="update('mbusVia', 'tcp')">A gateway on the network</button>
      </div>
      <p class="form-hint">{{ mbusVia === 'tcp' ? 'An M-Bus gateway or a serial server such as ser2net, in raw TCP mode, with the converter behind it. The port is in its settings.' : 'A USB or serial M-Bus level converter, which powers the bus. It is set to even parity at the speed below.' }} A bus has one master: while this runs, other software cannot read the meters.</p>
    </div>

    <template v-if="onSerial">
      <div class="form-group">
        <label class="form-label" for="ind-serial">Serial port</label>
        <input id="ind-serial" class="input" list="ind-serial-ports" placeholder="/dev/ttyUSB0" :value="modelValue.serialPort ?? ''" @input="update('serialPort', ($event.target as HTMLInputElement).value)" />
        <datalist id="ind-serial-ports">
          <option v-for="p in serialPorts" :key="p.path" :value="p.path">{{ p.name }}</option>
        </datalist>
      </div>
      <div v-if="mbus" class="form-group">
        <label class="form-label" for="ind-mbaud">Speed</label>
        <select id="ind-mbaud" class="select" :value="String(device.baud ?? 2400)" @change="setDevice('baud', ($event.target as HTMLSelectElement).value === '2400' ? undefined : ($event.target as HTMLSelectElement).value, true)">
          <option value="300">300 baud</option><option value="2400">2400 baud (most meters)</option><option value="9600">9600 baud</option>
        </select>
      </div>
      <div v-if="serial" class="pair">
        <div class="form-group">
          <label class="form-label" for="ind-baud">Speed, bits a second</label>
          <input id="ind-baud" class="input" inputmode="numeric" placeholder="19200" :value="shown('baud')" @input="setDevice('baud', ($event.target as HTMLInputElement).value, true)" />
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-parity">Parity</label>
          <select id="ind-parity" class="select" :value="shown('parity') || 'even'" @change="setDevice('parity', ($event.target as HTMLSelectElement).value)">
            <option value="even">even</option><option value="odd">odd</option><option value="none">none</option>
          </select>
        </div>
      </div>
    </template>
    <PubSubSettings v-else-if="pubsub" :connection="modelValue" :device="device" @patch="patch" @set="setDevice" />
    <GooseSettings v-else-if="goose" :connection="modelValue" :device="device" :points="modelValue.points ?? []" @patch="patch" @set="setDevice" />
    <div v-else class="pair">
      <div class="form-group grow">
        <label class="form-label" for="ind-host">{{ addressLabel }}</label>
        <input id="ind-host" class="input" :placeholder="addressExample" spellcheck="false" :list="ttn ? 'ind-clusters' : undefined" :value="modelValue.host ?? ''" @input="update('host', ($event.target as HTMLInputElement).value.trim())" />
        <datalist v-if="ttn" id="ind-clusters"><option v-for="c in CLUSTERS" :key="c" :value="c" /></datalist>
      </div>
      <div v-if="PORTS[protocol] || (canBus && canVia === 'tcp') || mbus" class="form-group port">
        <label class="form-label" for="ind-port">Port</label>
        <input id="ind-port" class="input" inputmode="numeric" :placeholder="canBus ? '4001' : mbus ? '10001' : String(PORTS[protocol])" :value="modelValue.port ?? ''" @input="update('port', Number(($event.target as HTMLInputElement).value) || undefined)" />
      </div>
    </div>

    <p v-if="brokerSaid" class="form-hint below">{{ brokerSaid }}</p>

    <div v-if="canBus && canVia !== 'socketcan'" class="form-group">
      <label class="form-label" for="ind-bitrate">Bit rate</label>
      <select id="ind-bitrate" class="select" :value="String(device.bitrate ?? (j1939 ? 250000 : canopen ? 125000 : 500000))" @change="setDevice('bitrate', ($event.target as HTMLSelectElement).value, true)">
        <option v-for="k in CAN_RATES" :key="k" :value="String(k * 1000)">{{ k >= 1000 ? '1 Mbit/s' : `${k} kbit/s` }}</option>
      </select>
    </div>
    <CanopenSettings v-if="canopen" :device="device" @set="setDevice" />
    <template v-if="can">
      <div class="form-group">
        <label class="form-label">DBC file</label>
        <div style="display: flex; gap: 8px">
          <label class="pb-btn small">Load a DBC file<input type="file" accept=".dbc,.txt" style="display: none" @change="loadDbc" /></label>
          <button v-if="device.dbc" type="button" class="pb-btn small" @click="setDevice('dbc', undefined)">Forget it</button>
        </div>
        <p class="form-hint">{{ dbcSaid }} Loading it puts every signal in the points; a write sends its message once, with the message's other signals as last heard.</p>
        <p v-if="dbcProblem" class="form-hint" style="color: var(--color-error)">{{ dbcProblem }}</p>
      </div>
    </template>

    <div v-if="protocol === 's7'" class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-rack">Rack</label>
        <input id="ind-rack" class="input" inputmode="numeric" placeholder="0" :value="shown('rack')" @input="setDevice('rack', ($event.target as HTMLInputElement).value, true)" />
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-slot">Slot</label>
        <input id="ind-slot" class="input" inputmode="numeric" placeholder="1" :value="shown('slot')" @input="setDevice('slot', ($event.target as HTMLInputElement).value, true)" />
      </div>
    </div>
    <p v-if="protocol === 's7'" class="form-hint below">Slot 1 for an S7-1200 or S7-1500, 2 for an S7-300. On an S7-1200 or S7-1500, allow PUT/GET in the CPU's protection settings, and turn off optimized block access for the data blocks to read.</p>
    <template v-else-if="protocol === 'melsec'">
      <div class="pair">
        <div class="form-group">
          <label class="form-label" for="ind-series">CPU</label>
          <select id="ind-series" class="select" :value="shown('series') || 'q'" @change="setDevice('series', ($event.target as HTMLSelectElement).value === 'q' ? '' : ($event.target as HTMLSelectElement).value)">
            <option value="q">Q or L (or iQ-R in Q mode)</option>
            <option value="iqr">iQ-R or iQ-L</option>
            <option value="iqf">iQ-F (FX5)</option>
          </select>
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-code">Code</label>
          <select id="ind-code" class="select" :value="shown('code') || 'binary'" @change="setDevice('code', ($event.target as HTMLSelectElement).value === 'binary' ? '' : ($event.target as HTMLSelectElement).value)">
            <option value="binary">binary</option>
            <option value="ascii">ASCII</option>
          </select>
        </div>
      </div>
      <p class="form-hint below">The port and code are the ones the PLC's Ethernet settings open for SLMP (MC protocol): there is no standard port. A PLC set for the other code does not answer. On a Q or L CPU, enable online change there for writes. X and Y are octal on an iQ-F, as GX Works3 shows them.</p>
    </template>
    <template v-else-if="protocol === 'fins'">
      <div class="pair">
        <div class="form-group">
          <label class="form-label" for="ind-ftransport">Transport</label>
          <select id="ind-ftransport" class="select" :value="shown('transport') || 'udp'" @change="setDevice('transport', ($event.target as HTMLSelectElement).value === 'udp' ? '' : ($event.target as HTMLSelectElement).value)">
            <option value="udp">FINS/UDP</option>
            <option value="tcp">FINS/TCP</option>
          </select>
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-fnode">PLC's node number</label>
          <input id="ind-fnode" class="input" inputmode="numeric" placeholder="from its IP address" :value="shown('node')" @input="setDevice('node', ($event.target as HTMLInputElement).value, true)" />
        </div>
      </div>
      <p class="form-hint below">Over UDP the PLC's FINS node is the last number of its IP address unless given; a frame to the wrong node goes unanswered. FINS/TCP must be turned on for the port, and then gives the node numbers itself. Writes need the CPU in MONITOR or RUN.</p>
    </template>
    <template v-else-if="protocol === 'knx'">
      <div class="form-group">
        <label class="form-label" for="ind-kconn">Through</label>
        <select id="ind-kconn" class="select" :value="shown('connection') || 'tunnel'" @change="setDevice('connection', ($event.target as HTMLSelectElement).value === 'tunnel' ? '' : ($event.target as HTMLSelectElement).value)">
          <option value="tunnel">An IP interface (tunnelling)</option>
          <option value="tcp">An IP interface, over TCP</option>
          <option value="routing">IP routing (multicast)</option>
        </select>
      </div>
      <p class="form-hint below">{{ knxSaid }}</p>
    </template>
    <div v-else-if="protocol === 'iec104'" class="form-group">
      <label class="form-label" for="ind-ica">Common address</label>
      <input id="ind-ica" class="input" inputmode="numeric" placeholder="1" :value="shown('common_address')" @input="setDevice('common_address', ($event.target as HTMLInputElement).value, true)" />
      <p class="form-hint">The station's address, as its configuration says; a point can name another, 2/4001. Most stations take commands only from masters they are set up for: ask for this computer's address to be added.</p>
    </div>
    <Iec61850Settings v-else-if="protocol === 'iec61850'" :device="device" :points="modelValue.points ?? []" @patch="(d) => update('device', d)" @set="setDevice" @load="patch" />
    <div v-else-if="protocol === 'logix'" class="form-group">
      <label class="form-label" for="ind-lslot">Slot</label>
      <input id="ind-lslot" class="input" inputmode="numeric" placeholder="0" :value="shown('slot')" @input="setDevice('slot', ($event.target as HTMLInputElement).value, true)" />
      <p class="form-hint">The controller's slot in the chassis: 0 for a CompactLogix. A route through modules, or a Micro800, is under More settings.</p>
    </div>
    <template v-else-if="protocol === 'ads'">
      <div class="form-row">
        <div class="form-group">
          <label class="form-label" for="ind-target">PLC's AMS NetId</label>
          <input id="ind-target" class="input" placeholder="asked of the PLC" spellcheck="false" :value="shown('target_net_id')" @input="setDevice('target_net_id', ($event.target as HTMLInputElement).value)" />
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-amsport">AMS port</label>
          <input id="ind-amsport" class="input" inputmode="numeric" placeholder="851" :value="shown('ams_port')" @input="setDevice('ams_port', ($event.target as HTMLInputElement).value, true)" />
        </div>
      </div>
      <p class="form-hint below">851 for the first TwinCAT 3 PLC, 852 for the second, 801 for TwinCAT 2. The PLC needs a route for this computer, made in TwinCAT XAE (SYSTEM, Routes) or from its tray icon. TwinCAT takes one ADS connection from a computer, so XAE online on this computer takes it from this gateway.</p>
      <div class="writes cov">
        <div>
          <b>Changes as they happen</b>
          <small>The PLC sends each change, looking every {{ modelValue.intervalMs || 1000 }} ms, instead of every point being read. For one runtime per PLC.</small>
        </div>
        <button type="button" class="pb-switch" role="switch" :aria-checked="modelValue.device?.notify === true" aria-label="Changes as they happen" @click="setDevice('notify', modelValue.device?.notify === true ? undefined : true)" />
      </div>
    </template>
    <template v-else-if="protocol === 'bacnet'">
      <div class="form-row">
        <div class="form-group">
          <label class="form-label" for="ind-devid">Device instance</label>
          <input id="ind-devid" class="input" inputmode="numeric" placeholder="optional" :value="shown('device_id')" @input="setDevice('device_id', ($event.target as HTMLInputElement).value, true)" />
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-prio">Write priority</label>
          <input id="ind-prio" class="input" inputmode="numeric" placeholder="16" :value="shown('priority')" @input="setDevice('priority', ($event.target as HTMLInputElement).value, true)" />
        </div>
      </div>
      <p class="form-hint below">Writes command a present value at this priority, 1 highest to 16 lowest. Sending nothing (null) gives the priority back. The instance, if given, is checked when it connects.</p>
      <div class="writes cov">
        <div>
          <b>Changes of value</b>
          <small>The device sends each change, instead of being read every {{ modelValue.intervalMs || 1000 }} ms. Only present values.</small>
        </div>
        <button type="button" class="pb-switch" role="switch" :aria-checked="modelValue.device?.cov === true" aria-label="Changes of value" @click="setDevice('cov', modelValue.device?.cov === true ? undefined : true)" />
      </div>
    </template>
    <div v-else-if="modbus" class="form-group">
      <label class="form-label" for="ind-unit">Unit id</label>
      <input id="ind-unit" class="input" inputmode="numeric" placeholder="1" :value="shown('unit')" @input="setDevice('unit', ($event.target as HTMLInputElement).value, true)" />
    </div>
    <template v-else-if="protocol === 'opcua'">
      <div class="form-group">
        <label class="form-label" for="ind-policy">Security</label>
        <select id="ind-policy" class="select" :value="shown('security_policy') || 'None'" @change="setDevice('security_policy', ($event.target as HTMLSelectElement).value === 'None' ? '' : ($event.target as HTMLSelectElement).value)">
          <option value="None">None</option>
          <option value="Basic256Sha256">Basic256Sha256</option>
          <option value="Aes128Sha256RsaOaep">Aes128Sha256RsaOaep</option>
          <option value="Aes256Sha256RsaPss">Aes256Sha256RsaPss</option>
        </select>
        <p class="form-hint">With a policy, the server may first need to trust this computer's certificate: its log says when.</p>
      </div>
    </template>
    <div v-if="protocol === 'opcua' || broker || pubsubBroker" class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-user">User</label>
        <input id="ind-user" class="input" :placeholder="ttn ? 'my-app@ttn' : 'none'" autocomplete="off" :value="shown('username')" @input="setDevice('username', ($event.target as HTMLInputElement).value)" />
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-pass">{{ ttn ? 'API key' : 'Password' }}</label>
        <input id="ind-pass" class="input" type="password" autocomplete="new-password" :value="shown('password')" @input="setDevice('password', ($event.target as HTMLInputElement).value)" />
      </div>
    </div>
    <div v-if="protocol === 'sparkplug'" class="form-group">
      <label class="form-label" for="ind-groups">Groups to listen to</label>
      <input id="ind-groups" class="input" placeholder="all of them" :value="Array.isArray(device.group) ? (device.group as string[]).join(', ') : ''" @input="update('device', { ...device, group: ($event.target as HTMLInputElement).value.split(',').map((g) => g.trim()).filter(Boolean) })" />
      <p class="form-hint">Sparkplug group ids, with commas. Each node's metrics arrive by group, node and name, as plant/line1/Speed under the device's prefix.</p>
    </div>
    <p v-if="ttn" class="form-hint below">The application's username and an API key, both from its Integrations, MQTT page in the console. The key needs to read application traffic, and to write downlinks for writes.</p>
    <div v-if="protocol === 'zigbee2mqtt'" class="form-group">
      <label class="form-label" for="ind-base">Base topic</label>
      <input id="ind-base" class="input" placeholder="zigbee2mqtt" spellcheck="false" :value="shown('base_topic')" @input="setDevice('base_topic', ($event.target as HTMLInputElement).value)" />
    </div>
    <div v-if="protocol === 'zwave-js-ui'" class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-prefix">Prefix</label>
        <input id="ind-prefix" class="input" placeholder="zwave" spellcheck="false" :value="shown('prefix')" @input="setDevice('prefix', ($event.target as HTMLInputElement).value)" />
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-gwname">Gateway name</label>
        <input id="ind-gwname" class="input" placeholder="learned" spellcheck="false" :value="shown('gateway_name')" @input="setDevice('gateway_name', ($event.target as HTMLInputElement).value)" />
      </div>
    </div>
    <p v-if="protocol === 'zwave-js-ui'" class="form-hint below">The Prefix and Name in its MQTT settings. The name is learned from its topics when left out.</p>
    <div v-if="protocol === 'chirpstack'" class="form-group">
      <label class="form-label" for="ind-app">Application id</label>
      <input id="ind-app" class="input" placeholder="all of them" spellcheck="false" :value="shown('application')" @input="setDevice('application', ($event.target as HTMLInputElement).value)" />
    </div>
    <div v-if="lorawan" class="form-group">
      <label class="form-label" for="ind-stale">Uncertain after, minutes with no uplink</label>
      <input id="ind-stale" class="input" inputmode="numeric" placeholder="never" :value="shown('stale_minutes')" @input="setDevice('stale_minutes', ($event.target as HTMLInputElement).value, true)" />
      <p class="form-hint">A sensor that sends every 15 minutes is in doubt after 40 or so: its values are kept, marked uncertain.</p>
    </div>

    <div v-if="(hasPoints(protocol) || mtconnect) && !pushes" class="form-group">
      <label class="form-label" for="ind-interval">{{ protocol === 'opcua' ? 'Changes at most every' : mtconnect ? 'Ask what changed every' : 'Read every' }}, ms</label>
      <input id="ind-interval" class="input" inputmode="numeric" :placeholder="mbus ? '60000' : '1000'" :value="modelValue.intervalMs ?? ''" @input="update('intervalMs', Number(($event.target as HTMLInputElement).value) || undefined)" />
    </div>

    <p v-if="canopen" class="form-hint">Objects are read with SDO this often; one a PDO carries comes as the node sends it. A node's state comes with its heartbeat, and an emergency as it is sent.</p>
    <p v-if="mbus" class="form-hint">Each meter is read in turn, a second or so each at 2400 baud. A battery meter allows only so many reads a day: once a minute or slower suits most. Meters are only read here: nothing is ever sent to one.</p>
    <div v-if="mtconnect" class="writes cov">
      <div>
        <b>Changes as they happen</b>
        <small>The agent sends what changed on one request, at most every {{ modelValue.intervalMs || 1000 }} ms, instead of being asked each time. An agent that does not stream is asked as before.</small>
      </div>
      <button type="button" class="pb-switch" role="switch" :aria-checked="device.stream === true" aria-label="Changes as they happen" @click="setDevice('stream', device.stream === true ? undefined : true)" />
    </div>
    <p v-if="mtconnect" class="form-hint">MTConnect only reads: nothing is ever sent to a machine.</p>
    <p v-else-if="pubsub" class="form-hint">PubSub is only heard here: nothing is ever sent to a publisher. Its fields arrive as they are heard; keep the ones you want as jacks by listening.</p>
    <p v-else-if="goose" class="form-hint">GOOSE is only listened to here: nothing is ever sent on the station bus, where a frame could trip a breaker. Each point comes as its stream changes, within milliseconds of the event.</p>
    <div v-else-if="!mbus" class="writes">
      <div>
        <b>Let cables write to it</b>
        <small>{{ writesSaid }}</small>
      </div>
      <button type="button" class="pb-switch" role="switch" :aria-checked="modelValue.writes === true" aria-label="Let cables write to it" @click="update('writes', modelValue.writes !== true)" />
    </div>

    <PointsTable v-if="hasPoints(protocol)" :model-value="modelValue.points" :connection="modelValue" @update:model-value="(p: PointConfig[]) => update('points', p)" />

    <CollapsibleSection title="More settings">
      <div class="form-group">
        <label class="form-label" for="ind-ns">Address prefix</label>
        <input id="ind-ns" class="input" :placeholder="namespaceOf(protocol as Protocol)" :value="modelValue.namespace ?? ''" @input="update('namespace', ($event.target as HTMLInputElement).value)" />
      </div>
      <div v-if="protocol === 'zigbee2mqtt'" class="writes">
        <div>
          <b>Ask for state at the start</b>
          <small>Mains powered devices not heard from are asked for their state once, a few each second. Battery devices answer only when they wake.</small>
        </div>
        <button type="button" class="pb-switch" role="switch" :aria-checked="readOnStart" aria-label="Ask for state at the start" @click="setDevice('read_on_start', readOnStart ? false : undefined)" />
      </div>
      <template v-if="mtconnect">
        <div class="form-group">
          <label class="form-label" for="ind-mdev">Machines</label>
          <input id="ind-mdev" class="input" placeholder="every one" spellcheck="false" :value="machines" @input="setMachines(($event.target as HTMLInputElement).value)" />
          <p class="form-hint">The device names the agent gives, with commas between: only these come in.</p>
        </div>
        <div class="writes">
          <div>
            <b>Group by component</b>
            <small>Each data item under its components' names, such as base/X/Xact, as the agent's model nests them.</small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="device.paths === true" aria-label="Group by component" @click="setDevice('paths', device.paths === true ? undefined : true)" />
        </div>
      </template>
      <div v-if="ttn" class="form-group">
        <label class="form-label" for="ind-tapp">Application, as its topics name it</label>
        <input id="ind-tapp" class="input" placeholder="the user, such as my-app@ttn" spellcheck="false" :value="shown('application')" @input="setDevice('application', ($event.target as HTMLInputElement).value)" />
      </div>
      <PubSubSettings v-if="pubsub" more :connection="modelValue" :device="device" @patch="patch" @set="setDevice" />
      <GooseSettings v-if="goose" more :connection="modelValue" :device="device" :points="modelValue.points ?? []" @patch="patch" @set="setDevice" />
      <Iec61850Settings v-if="protocol === 'iec61850'" more :device="device" :points="modelValue.points ?? []" @patch="(d) => update('device', d)" @set="setDevice" @load="patch" />
      <div v-if="broker || pubsubBroker" class="form-group">
        <label class="form-label" for="ind-client">Client id</label>
        <input id="ind-client" class="input" placeholder="one of its own" spellcheck="false" :value="shown('client_id')" @input="setDevice('client_id', ($event.target as HTMLInputElement).value)" />
        <p class="form-hint">A broker drops a client when another connects with its id.</p>
      </div>
      <div v-if="protocol === 'bacnet'" class="form-group">
        <label class="form-label" for="ind-lport">Local port</label>
        <input id="ind-lport" class="input" inputmode="numeric" placeholder="any" :value="shown('local_port')" @input="setDevice('local_port', ($event.target as HTMLInputElement).value, true)" />
        <p class="form-hint">47808 for a device that answers only to that port. Only one program on this computer can have it.</p>
      </div>
      <div v-if="protocol === 'ads'" class="form-group">
        <label class="form-label" for="ind-amsnet">This computer's AMS NetId</label>
        <input id="ind-amsnet" class="input" placeholder="its address and .1.1" spellcheck="false" :value="shown('ams_net_id')" @input="setDevice('ams_net_id', ($event.target as HTMLInputElement).value)" />
        <p class="form-hint">As the PLC's route for this computer names it. On the PLC's own computer, leave it empty: TwinCAT gives one.</p>
      </div>
      <template v-if="protocol === 'logix'">
        <div class="form-group">
          <label class="form-label" for="ind-route">Route, in place of the slot</label>
          <input id="ind-route" class="input" placeholder="1,2,2,10.0.0.9,1,0" :value="shown('route')" @input="setDevice('route', ($event.target as HTMLInputElement).value)" />
          <p class="form-hint">The path through modules, port and address pairs; direct for a Micro800.</p>
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-msg">Messaging</label>
          <select id="ind-msg" class="select" :value="shown('messaging') || 'connected'" @change="setDevice('messaging', ($event.target as HTMLSelectElement).value === 'connected' ? '' : ($event.target as HTMLSelectElement).value)">
            <option value="connected">connected (falls back by itself)</option>
            <option value="unconnected">unconnected</option>
          </select>
        </div>
      </template>
      <template v-if="protocol === 'knx'">
        <div class="writes">
          <div>
            <b>Ask for values at the start</b>
            <small>Each readable group address is asked for its value once connected, a few each second. Off: values come as the bus sends them.</small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="device.read_on_start !== false" aria-label="Ask for values at the start" @click="setDevice('read_on_start', device.read_on_start === false ? undefined : false)" />
        </div>
        <div class="form-group">
          <label class="form-label" for="ind-kia">Individual address</label>
          <input id="ind-kia" class="input" placeholder="15.15.250" spellcheck="false" :value="shown('individual_address')" @input="setDevice('individual_address', ($event.target as HTMLInputElement).value)" />
          <p class="form-hint">The address routing sends as, free in the ETS project. A tunnel is given one by its interface.</p>
        </div>
      </template>
      <template v-if="can">
        <div v-if="canVia !== 'socketcan'" class="writes">
          <div>
            <b>Listen only</b>
            <small>The adapter sends nothing on the bus, not even the acknowledgements other nodes need. For a bus with other nodes on it only.<template v-if="j1939"> VIN, nodes, DM2 and requested points need it off: they ask the bus.</template></small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="device.listen_only === true" aria-label="Listen only" @click="setDevice('listen_only', device.listen_only === true ? undefined : true)" />
        </div>
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-stale">Uncertain after, ms unheard</label>
            <input id="ind-stale" class="input" inputmode="numeric" placeholder="3 cycles" :value="shown('stale_ms')" @input="setDevice('stale_ms', ($event.target as HTMLInputElement).value, true)" />
          </div>
          <div v-if="canVia === 'serial'" class="form-group">
            <label class="form-label" for="ind-cbaud">Serial speed</label>
            <input id="ind-cbaud" class="input" inputmode="numeric" placeholder="115200" :value="shown('serial_baud')" @input="setDevice('serial_baud', ($event.target as HTMLInputElement).value, true)" />
          </div>
        </div>
        <p class="form-hint below">A message not heard for three times its DBC cycle time makes its signals uncertain; 0 never. The serial speed matters only for adapters that are not USB.</p>
        <div v-if="j1939" class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-sa">Sends from address</label>
            <input id="ind-sa" class="input" inputmode="numeric" placeholder="249" :value="shown('address')" @input="setDevice('address', ($event.target as HTMLInputElement).value, true)" />
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-req">Ask again every, seconds</label>
            <input id="ind-req" class="input" inputmode="numeric" placeholder="10" :value="shown('request_s')" @input="setDevice('request_s', ($event.target as HTMLInputElement).value, true)" />
          </div>
        </div>
        <p v-if="j1939" class="form-hint below">Requests and writes go from this address, 249 (a service tool's) unless set; the gateway does not claim it, so pick one no node on the bus uses. Points marked request, and DM2, are asked for again this often.</p>
      </template>
      <template v-if="protocol === 'iec104'">
        <div class="writes">
          <div>
            <b>Ask for all values at the start</b>
            <small>A general interrogation once connected, and the counters read. Off: values come as the station sends them.</small>
          </div>
          <button type="button" class="pb-switch" role="switch" :aria-checked="device.interrogate !== false" aria-label="Ask for all values at the start" @click="setDevice('interrogate', device.interrogate === false ? undefined : false)" />
        </div>
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-igi">Ask again every, seconds</label>
            <input id="ind-igi" class="input" inputmode="numeric" placeholder="never" :value="shown('interrogation_s')" @input="setDevice('interrogation_s', ($event.target as HTMLInputElement).value, true)" />
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-ici">Read counters every, seconds</label>
            <input id="ind-ici" class="input" inputmode="numeric" placeholder="never" :value="shown('counter_interrogation_s')" @input="setDevice('counter_interrogation_s', ($event.target as HTMLInputElement).value, true)" />
          </div>
        </div>
        <p class="form-hint below">A station sends changes by itself, but counters, such as energy, only when asked.</p>
      </template>
      <template v-if="protocol === 'fins'">
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-flocal">This computer's node number</label>
            <input id="ind-flocal" class="input" inputmode="numeric" placeholder="from its IP address" :value="shown('local_node')" @input="setDevice('local_node', ($event.target as HTMLInputElement).value, true)" />
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-fnetwork">Network</label>
            <input id="ind-fnetwork" class="input" inputmode="numeric" placeholder="0" :value="shown('network')" @input="setDevice('network', ($event.target as HTMLInputElement).value, true)" />
          </div>
        </div>
      </template>
      <template v-if="protocol === 'melsec'">
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-transport">Transport</label>
            <select id="ind-transport" class="select" :value="shown('transport') || 'tcp'" @change="setDevice('transport', ($event.target as HTMLSelectElement).value === 'tcp' ? '' : ($event.target as HTMLSelectElement).value)">
              <option value="tcp">TCP</option><option value="udp">UDP</option>
            </select>
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-frame">Frame</label>
            <select id="ind-frame" class="select" :value="shown('frame') || '3e'" @change="setDevice('frame', ($event.target as HTMLSelectElement).value === '3e' ? '' : ($event.target as HTMLSelectElement).value)">
              <option value="3e">3E</option><option value="4e">4E</option>
            </select>
          </div>
        </div>
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-station">Station, for another one</label>
            <input id="ind-station" class="input" inputmode="numeric" placeholder="255, this one" :value="shown('station')" @input="setDevice('station', ($event.target as HTMLInputElement).value, true)" />
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-network">Network</label>
            <input id="ind-network" class="input" inputmode="numeric" placeholder="0" :value="shown('network')" @input="setDevice('network', ($event.target as HTMLInputElement).value, true)" />
          </div>
        </div>
      </template>
      <template v-if="protocol === 's7'">
        <div class="form-group">
          <label class="form-label" for="ind-conn">Connection type</label>
          <select id="ind-conn" class="select" :value="shown('connection') || 'pg'" @change="setDevice('connection', ($event.target as HTMLSelectElement).value === 'pg' ? '' : ($event.target as HTMLSelectElement).value)">
            <option value="pg">pg</option><option value="op">op</option><option value="basic">basic</option>
          </select>
        </div>
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-ltsap">Local TSAP, for a LOGO! or S7-200</label>
            <input id="ind-ltsap" class="input" placeholder="01.00" :value="shown('local_tsap')" @input="setDevice('local_tsap', ($event.target as HTMLInputElement).value)" />
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-rtsap">Remote TSAP</label>
            <input id="ind-rtsap" class="input" placeholder="02.00" :value="shown('remote_tsap')" @input="setDevice('remote_tsap', ($event.target as HTMLInputElement).value)" />
          </div>
        </div>
      </template>
      <template v-if="protocol === 'modbus'">
        <div class="form-group">
          <label class="form-label" for="ind-framing">Framing</label>
          <select id="ind-framing" class="select" :value="shown('framing') || 'tcp'" @change="setDevice('framing', ($event.target as HTMLSelectElement).value === 'tcp' ? '' : ($event.target as HTMLSelectElement).value)">
            <option value="tcp">Modbus TCP</option><option value="rtu">RTU frames, for a serial gateway</option>
          </select>
        </div>
      </template>
      <CanopenSettings v-if="canopen" more :serial="canVia === 'serial'" :device="device" @set="setDevice" />
      <template v-if="mbus">
        <div class="pair">
          <div class="form-group">
            <label class="form-label" for="ind-slack">Extra wait for a reply, ms</label>
            <input id="ind-slack" class="input" inputmode="numeric" :placeholder="mbusVia === 'tcp' ? '300' : '50'" :value="shown('slack_ms')" @input="setDevice('slack_ms', ($event.target as HTMLInputElement).value, true)" />
          </div>
          <div class="form-group">
            <label class="form-label" for="ind-retries">Tries again</label>
            <input id="ind-retries" class="input" inputmode="numeric" placeholder="2" :value="shown('retries')" @input="setDevice('retries', ($event.target as HTMLInputElement).value, true)" />
          </div>
        </div>
        <p class="form-hint below">Added to every wait for a meter, for converters and gateways that add delay of their own; raise it if a meter answers only now and then. A request without a valid reply is sent again this many times.</p>
      </template>
      <div v-if="!broker && !mbus && !pubsub && !goose" class="form-group">
        <label class="form-label" for="ind-timeout">Wait for an answer, ms</label>
        <input id="ind-timeout" class="input" inputmode="numeric" :placeholder="modbus ? '1000' : protocol === 'iec104' ? '10000' : canBus ? '2000' : protocol === 'opcua' || mtconnect || protocol === 'knx' ? '5000' : '3000'" :value="shown('timeout_ms')" @input="setDevice('timeout_ms', ($event.target as HTMLInputElement).value, true)" />
      </div>
    </CollapsibleSection>
  </div>
</template>

<style scoped>
.pair { display: flex; flex-wrap: wrap; gap: 0 var(--sp3); }
.pair > .form-group { flex: 1; min-width: 140px; }
.pair > .grow { flex: 3; }
.pair > .port { flex: 1; max-width: 120px; min-width: 90px; }
.below { margin: calc(-1 * var(--sp2)) 0 var(--sp4); }
.writes { display: flex; align-items: center; gap: var(--sp3); margin-bottom: var(--sp4); padding: var(--sp3) 0; border-top: 1.5px solid var(--seam); border-bottom: 1.5px solid var(--seam); }
.writes > div { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.writes b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
.writes small { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
</style>

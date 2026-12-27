<script setup lang="ts">
// An industrial device: a Siemens S7 or Allen-Bradley PLC, a Modbus or
// BACnet device, an OPC UA server or a Sparkplug B broker. Where it is, the few
// settings its protocol needs, how often it is read, whether cables may
// write to it, and its points. The rest of the gateway's options (see
// clasp-bridge-host's protocols.rs) are under More settings, by the
// gateway's names.
import { computed, onMounted, ref } from 'vue'
import type { Connection } from '../../lib/types'
import type { PointConfig } from '../../lib/points'
import { deviceNoun, hasPoints } from '../../lib/industrial'
import { useDevices } from '../../composables/useDevices'
import CollapsibleSection from '../shared/CollapsibleSection.vue'
import PointsTable from './PointsTable.vue'

const props = defineProps<{ modelValue: Connection }>()
const emit = defineEmits<{ 'update:modelValue': [value: Connection] }>()

const protocol = computed(() => String(props.modelValue.protocol || props.modelValue.type))
const noun = computed(() => deviceNoun(protocol.value))
const serial = computed(() => protocol.value === 'modbus-rtu')
const modbus = computed(() => protocol.value === 'modbus' || serial.value)
const device = computed<Record<string, unknown>>(() => props.modelValue.device ?? {})

const PORTS: Record<string, number> = { modbus: 502, s7: 102, logix: 44818, ads: 48898, bacnet: 47808, sparkplug: 1883 }

function update(field: string, value: any) {
  emit('update:modelValue', { ...props.modelValue, [field]: value })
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

const shown = (key: string) => (device.value[key] === undefined ? '' : String(device.value[key]))

/** Modbus on the network or on a serial line: two gateways under one name. */
function connectBy(how: 'network' | 'serial') {
  const next = how === 'serial' ? 'modbus-rtu' : 'modbus'
  emit('update:modelValue', { ...props.modelValue, protocol: next, type: next })
}

const addressLabel = computed(() => {
  switch (protocol.value) {
    case 'opcua': return "The server's URL"
    case 'sparkplug': return "The broker's address"
    default: return `The ${noun.value}'s address`
  }
})
const addressExample = computed(() => (protocol.value === 'opcua' ? 'opc.tcp://10.0.0.7:4840' : protocol.value === 'sparkplug' ? 'localhost' : '10.0.0.7'))

const { listSerialPorts } = useDevices()
const serialPorts = ref<Array<{ path: string; name: string }>>([])
onMounted(async () => {
  try {
    serialPorts.value = (await listSerialPorts()) ?? []
  } catch {
    // No serial ports to offer: the path can still be typed.
  }
})

const writesSaid = computed(() =>
  protocol.value === 'sparkplug'
    ? 'Values sent to it go to the edge nodes as commands. Off: it is only read.'
    : `Points you make readwrite take values from cables and go to the ${noun.value}. Off: nothing is ever written to it.`,
)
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

    <template v-if="serial">
      <div class="form-group">
        <label class="form-label" for="ind-serial">Serial port</label>
        <input id="ind-serial" class="input" list="ind-serial-ports" placeholder="/dev/ttyUSB0" :value="modelValue.serialPort ?? ''" @input="update('serialPort', ($event.target as HTMLInputElement).value)" />
        <datalist id="ind-serial-ports">
          <option v-for="p in serialPorts" :key="p.path" :value="p.path">{{ p.name }}</option>
        </datalist>
      </div>
      <div class="pair">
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
    <div v-else class="pair">
      <div class="form-group grow">
        <label class="form-label" for="ind-host">{{ addressLabel }}</label>
        <input id="ind-host" class="input" :placeholder="addressExample" spellcheck="false" :value="modelValue.host ?? ''" @input="update('host', ($event.target as HTMLInputElement).value.trim())" />
      </div>
      <div v-if="PORTS[protocol]" class="form-group port">
        <label class="form-label" for="ind-port">Port</label>
        <input id="ind-port" class="input" inputmode="numeric" :placeholder="String(PORTS[protocol])" :value="modelValue.port ?? ''" @input="update('port', Number(($event.target as HTMLInputElement).value) || undefined)" />
      </div>
    </div>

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
    <div v-if="protocol === 'opcua' || protocol === 'sparkplug'" class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-user">User</label>
        <input id="ind-user" class="input" placeholder="none" autocomplete="off" :value="shown('username')" @input="setDevice('username', ($event.target as HTMLInputElement).value)" />
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-pass">Password</label>
        <input id="ind-pass" class="input" type="password" autocomplete="new-password" :value="shown('password')" @input="setDevice('password', ($event.target as HTMLInputElement).value)" />
      </div>
    </div>
    <div v-if="protocol === 'sparkplug'" class="form-group">
      <label class="form-label" for="ind-groups">Groups to listen to</label>
      <input id="ind-groups" class="input" placeholder="all of them" :value="Array.isArray(device.group) ? (device.group as string[]).join(', ') : ''" @input="update('device', { ...device, group: ($event.target as HTMLInputElement).value.split(',').map((g) => g.trim()).filter(Boolean) })" />
      <p class="form-hint">Sparkplug group ids, with commas. Each node's metrics arrive by group, node and name, as plant/line1/Speed under the device's prefix.</p>
    </div>

    <div v-if="hasPoints(protocol)" class="form-group">
      <label class="form-label" for="ind-interval">{{ protocol === 'opcua' ? 'Changes at most every' : 'Read every' }}, ms</label>
      <input id="ind-interval" class="input" inputmode="numeric" placeholder="1000" :value="modelValue.intervalMs ?? ''" @input="update('intervalMs', Number(($event.target as HTMLInputElement).value) || undefined)" />
    </div>

    <div class="writes">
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
        <input id="ind-ns" class="input" :placeholder="`/${protocol === 'modbus-rtu' ? 'modbus' : protocol}`" :value="modelValue.namespace ?? ''" @input="update('namespace', ($event.target as HTMLInputElement).value)" />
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
      <div v-if="protocol !== 'sparkplug'" class="form-group">
        <label class="form-label" for="ind-timeout">Wait for an answer, ms</label>
        <input id="ind-timeout" class="input" inputmode="numeric" :placeholder="modbus ? '1000' : protocol === 'opcua' ? '5000' : '3000'" :value="shown('timeout_ms')" @input="setDevice('timeout_ms', ($event.target as HTMLInputElement).value, true)" />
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

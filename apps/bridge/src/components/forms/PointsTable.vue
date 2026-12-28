<script setup lang="ts">
// The points of an industrial device: one row a point, each a param under
// the device's namespace and a jack on its card. A tag list from PLC
// software or a spreadsheet comes in as CSV (a TIA Portal tag table and a
// Studio 5000 tag export read as they are), and a device that describes
// itself (an OPC UA server, a Logix controller) can be looked through for
// points to add.
import { computed, ref } from 'vue'
import { pointFrom, type Found } from '../../lib/browse'
import { browses, deviceNoun } from '../../lib/industrial'
import { ACCESS, ORDERS, TYPES, pointsFromCsv, pointsToCsv, accessOf, type PointConfig } from '../../lib/points'
import type { Connection } from '../../lib/types'
import { useNotifications } from '../../composables/useNotifications'
import PointBrowser from './PointBrowser.vue'

const props = defineProps<{ modelValue: PointConfig[] | undefined; connection: Partial<Connection> }>()
const emit = defineEmits<{ 'update:modelValue': [points: PointConfig[]] }>()

const points = computed(() => props.modelValue ?? [])
const protocol = computed(() => String(props.connection.protocol || props.connection.type))
const noun = computed(() => deviceNoun(protocol.value))
// OPC UA, Logix, ADS and BACnet values come typed from the device (KNX
// ones from the datapoint type), and S7
// and MELSEC and Omron ones in the CPU's byte order: only Modbus takes a
// byte order.
const typed = computed(() => ['opcua', 'logix', 'ads', 'bacnet', 'knx', 'iec104', 'iec61850', 'iec61850-goose', 'can', 'j1939', 'canopen', 'mbus'].includes(protocol.value))
// An M-Bus meter, and GOOSE, are only read.
const readOnly = computed(() => protocol.value === 'mbus' || protocol.value === 'iec61850-goose')
const modbus = computed(() => protocol.value.startsWith('modbus'))
const canBrowse = computed(() => browses(protocol.value))
// An M-Bus on a level converter is at its serial port.
const hasAddress = computed(() => {
  const c = props.connection
  const onSerial = (protocol.value === 'mbus' && c.mbusVia !== 'tcp') || (protocol.value === 'canopen' && (c.canVia ?? 'serial') === 'serial')
  // GOOSE can be looked for in a capture file, with no interface.
  if (protocol.value === 'iec61850-goose' && String(c.device?.capture ?? '').trim()) return true
  return !!String((onSerial ? c.serialPort : c.host) ?? '').trim()
})

const HINTS: Record<string, { source: string; example: string; csv: string }> = {
  s7: {
    source: 'An S7 address as STEP 7 writes it: DB1.DBD4, DB1.DBX0.1 for a bit, MW10, IW2. W for an int, D for a real or dint, B for a byte.',
    example: 'DB1.DBD0',
    csv: 'name,source,type,unit\ntemp,DB1.DBD0,float32,C',
  },
  melsec: {
    source: 'A device as GX Works writes it: D100, M0, X1F (hex), ZR1200, D100.F for one bit of a word. A 32-bit value takes two words, low word first.',
    example: 'D100',
    csv: 'name,source,type,unit\ntemp,D100,float32,C',
  },
  fins: {
    source: 'An address as CX-Programmer writes it: D100, W10.03 for one bit, 0.01, H5, E0_100, T5 or C3 (as a bool, its flag). A 32-bit value takes two words, low word first.',
    example: 'D100',
    csv: 'name,source,type,unit\ntemp,D100,float32,C',
  },
  logix: {
    source: "A tag's name as Studio 5000 writes it: Line_Speed, Pump.Amps, Recipe[3], Program:MainProgram.Step, Status.3 for one bit.",
    example: 'Line_Speed',
    csv: 'name,source,unit\nspeed,Line_Speed,m/min',
  },
  ads: {
    source: 'A symbol as TwinCAT writes it: MAIN.fTemp, GVL.aSpeeds[2], MAIN.stMotor.fAmps. Or an index group and offset, 0x4020:10, with a type.',
    example: 'MAIN.fTemp',
    csv: 'name,source,unit\ntemp,MAIN.fTemp,C',
  },
  knx: {
    source: 'A group address and its datapoint type, as ETS shows them: 1/2/3 9.001 or 1/2/3 DPST-9-1. A switch may leave the type off as a bool. Paste an ETS group address export to take them all.',
    example: '1/2/3 9.001',
    csv: 'name,source,access\nlamp,1/1/1 1.001,readwrite\ntemp,3/0/1 9.001,read',
  },
  can: {
    source: 'A signal of the DBC file, Message.Signal, or one written out as a DBC does: 0x123 8|16@1- (0.1,0). Loading a DBC file above fills this with every signal; remove the ones you do not need.',
    example: 'EngineData.EngineSpeed',
    csv: 'name,source,access\nrpm,EngineData.EngineSpeed,read\ngear,EngineData.Gear,readwrite',
  },
  canopen: {
    source: "The node (1 to 127), then the object's index in hex: 5 6041, or 5 6000.1 for subindex 1. With an EDS file, its name: 5 Statusword. One a PDO carries comes from the PDO; add sdo to always read it with SDO. Without an EDS file or a type, a value is unsigned. 5 state is the node's NMT state (written, an NMT command: operational, stopped, reset), 5 emcy its last emergency.",
    example: '5 6041',
    csv: 'name,source,type,access\nstatus,5 6041,uint16,read\noutputs,5 6200.1,uint8,readwrite\ntemp,5 6401.1,int16,read\nstate,5 state,,read',
  },
  mbus: {
    source: 'The meter, then its record: 5 energy for primary address 5, or 12345678 energy by the number printed on it. A record by name: energy, volume, power, flow temperature, return temperature, volume storage 1 for the last due date, power maximum. Or record 3 as sent, status for its error bits, meter for who it is. Energy comes in kWh, volume in m³, power in kW, temperatures in °C; give a unit, MWh or GJ, for another. A meter reporting an error makes its values uncertain.',
    example: '5 energy',
    csv: 'name,source,unit\nheat,5 energy,kWh\nheat_last_year,5 energy storage 1,MWh\nsupply,5 flow temperature,\nwater,12345678 volume,m³',
  },
  j1939: {
    source: 'A signal of the DBC file, EEC1.EngineSpeed, from any node, or from one: EEC1.EngineSpeed from 0. Add request for a message sent only when asked, such as engine hours. Or one the gateway reads itself: DM1 (active trouble codes and lamps), DM2 (previous ones), VIN, nodes. A value sent as not available is bad, not a number.',
    example: 'EEC1.EngineSpeed from 0',
    csv: 'name,source,access\nrpm,EEC1.EngineSpeed from 0,read\nhours,HOURS.EngineTotalHours from 0 request,read\nfaults,DM1,read',
  },
  iec104: {
    source: "An information object address, 4001, or 2/4001 under another station's common address. A written point names its command: 5001 single, 5002 double, 5003 step, 6001 float, scaled or normalized; add sbo to select before operate, as most breakers ask.",
    example: '4001',
    csv: 'name,source,access\nbreaker,100,read\ntrip,5000 single sbo,write',
  },
  iec61850: {
    source: 'An object reference and its functional constraint: LD0/MMXU1.TotW.mag.f[MX], LD0/XCBR1.Pos.stVal[ST] (0 to 3: intermediate, off, on, bad), LD0/PTOC1.StrVal.setMag.f[SP] for a setting; or the MMS name the IED lists. A whole data object, LD0/MMXU1.TotW[MX], reads as a map. LD0/CSWI1.Pos[CO] with access write is a control.',
    example: 'LD0/MMXU1.TotW.mag.f[MX]',
    csv: 'name,source,access,unit\npower,LD0/MMXU1.TotW.mag.f[MX],read,W\nbreaker,LD0/XCBR1.Pos.stVal[ST],read,\nclose,LD0/CSWI1.Pos[CO],write,',
  },
  'iec61850-goose': {
    source: 'A member of the data set a GOOSE control block sends, by its place: LD0/LLN0$GO$gcbTrip[0] for the first, [0.1] for a part of a structured member, with q[2] after it for the member holding its quality. Loading the station\'s SCD names every member; listening shows the streams heard.',
    example: 'LD0/LLN0$GO$gcbTrip[1]q[2]',
    csv: 'name,source\ntrip,LD0/LLN0$GO$gcbTrip[0.0]q[0.1]\nbreaker,LD0/LLN0$GO$gcbTrip[1]q[2]',
  },
  bacnet: {
    source: 'An object as building tools write it: AV3, analog-value:3, BO1, and a property after a dot (AI1.units), else its present value.',
    example: 'AV3',
    csv: 'name,source,unit\nsetpoint,AV3,C',
  },
  opcua: {
    source: 'A node id: ns=2;s=Line1.Temp, i=2258, or nsu=urn:plant;s=Temp.',
    example: 'ns=2;s=Temp',
    csv: 'name,source,unit\ntemp,ns=2;s=Line1.Temp,C',
  },
  modbus: {
    source: 'A register: 40001, hr:0, coil:5, 40001.3 for one bit, 40001@2 for unit 2.',
    example: '40001',
    csv: 'name,source,type,unit\ntemp,40001,float32,C',
  },
}
const hint = computed(() => HINTS[modbus.value ? 'modbus' : protocol.value] ?? HINTS.modbus)

const open = ref<number | null>(null)
const pasting = ref(false)
const browsing = ref(false)
const csv = ref('')
const csvProblem = ref('')
const replace = ref(true)
const sources = computed(() => points.value.map((p) => p.source))

function set(next: PointConfig[]) {
  emit('update:modelValue', next)
}

function update(i: number, change: (p: PointConfig) => void) {
  const next = points.value.map((p) => ({ ...p }))
  change(next[i])
  set(next)
}

/** Set field `key` of point `i`, leaving it out when emptied. */
function field(i: number, key: keyof PointConfig, raw: string, numeric = false) {
  update(i, (p) => {
    const rec = p as unknown as Record<string, unknown>
    if (raw.trim() === '') delete rec[key]
    else rec[key] = numeric && Number.isFinite(Number(raw)) ? Number(raw) : raw.trim()
  })
}

function setRange(i: number, end: 0 | 1, raw: string) {
  update(i, (p) => {
    const r: [number | undefined, number | undefined] = [p.range?.[0], p.range?.[1]]
    r[end] = raw.trim() === '' || !Number.isFinite(Number(raw)) ? undefined : Number(raw)
    if (r[0] === undefined && r[1] === undefined) delete p.range
    else p.range = [r[0] ?? 0, r[1] ?? 0]
  })
}

function scaleOf(p: PointConfig): { gain?: number; offset?: number } | null {
  return p.scale && !('raw' in p.scale) ? p.scale : null
}

function setScale(i: number, key: 'gain' | 'offset', raw: string) {
  update(i, (p) => {
    const s = { ...(scaleOf(p) ?? {}) }
    if (raw.trim() === '' || !Number.isFinite(Number(raw))) delete s[key]
    else s[key] = Number(raw)
    if (s.gain === undefined && s.offset === undefined) delete p.scale
    else p.scale = s
  })
}

function add() {
  const taken = new Set(points.value.map((p) => p.name))
  let n = points.value.length + 1
  while (taken.has(`point${n}`)) n++
  set([...points.value, { name: `point${n}`, source: '' }])
  open.value = null
}

function remove(i: number) {
  set(points.value.filter((_, j) => j !== i))
  open.value = null
}

function addFound(found: Found[]) {
  const taken = new Set(points.value.map((p) => p.name))
  set([...points.value, ...found.map((f) => pointFrom(f, taken))])
}

function readCsv() {
  try {
    const read = pointsFromCsv(csv.value)
    set(replace.value ? read : [...points.value, ...read])
    csvProblem.value = ''
    csv.value = ''
    pasting.value = false
  } catch (e) {
    csvProblem.value = (e as Error).message
  }
}

async function loadFile(e: Event) {
  const file = (e.target as HTMLInputElement).files?.[0]
  if (file) csv.value = await file.text()
}

async function saveCsv() {
  const api = window.clasp
  const { notify } = useNotifications()
  if (!api) return
  const result = await api.showSaveDialog({ title: 'Save the points', defaultPath: 'points.csv', filters: [{ name: 'CSV', extensions: ['csv'] }] })
  if (result.canceled || !result.filePath) return
  const written = await api.writeFile(result.filePath, pointsToCsv(points.value))
  if (written.success) notify(`Saved ${points.value.length} points`, 'success')
  else notify(`The points were not saved: ${written.error}`, 'error')
}

const num = (v: number | undefined) => (v === undefined ? '' : String(v))
</script>

<template>
  <div class="points">
    <div class="head">
      <div>
        <b>Points</b>
        <small>Each one a value under the device's address, and a jack on its card. {{ hint.source }}<template v-if="typed"> Type is optional: the {{ protocol === 'knx' ? 'datapoint type' : protocol === 'can' || protocol === 'j1939' ? 'DBC file' : protocol === 'mbus' ? 'meter' : protocol === 'canopen' ? 'EDS file, else the size the node sends,' : noun }} says it.</template></small>
      </div>
      <div class="tools">
        <button
          v-if="canBrowse" type="button" class="pb-btn small" :disabled="!hasAddress"
          :title="hasAddress ? '' : protocol === 'mbus' ? 'Give the serial port or gateway first' : protocol === 'canopen' ? 'Give the adapter first' : protocol === 'iec61850-goose' ? 'Give the interface or a capture file first' : `Give the ${noun}'s address first`" :aria-expanded="browsing" @click="browsing = !browsing"
        >Browse the {{ noun }}</button>
        <button type="button" class="pb-btn small" :aria-expanded="pasting" @click="pasting = !pasting">{{ pasting ? 'Close' : 'Paste CSV' }}</button>
        <button v-if="points.length" type="button" class="pb-btn quiet small" @click="saveCsv">Save as CSV</button>
      </div>
    </div>

    <PointBrowser v-if="browsing && hasAddress" :connection="connection" :have="sources" @add="addFound" @close="browsing = false" />

    <div v-if="pasting" class="paste">
      <small>
        The first row names the columns: name, source, and any of address, type, length, order, gain, offset, deadband, unit, min, max, access, group, arm, description. Commas, semicolons or tabs.
        <template v-if="protocol === 's7'"> A TIA Portal tag table reads as it is.</template>
        <template v-if="protocol === 'logix'"> A Studio 5000 tag export reads as it is: structures and arrays are left out, so browse for their members.</template>
      </small>
      <textarea v-model="csv" class="pb-textarea" rows="5" spellcheck="false" aria-label="Points as CSV" :placeholder="hint.csv" />
      <div class="tools">
        <label class="pb-btn small file">Load a file<input type="file" accept=".csv,.txt,text/csv,text/plain" hidden @change="loadFile" /></label>
        <label class="check"><input v-model="replace" type="checkbox" /> Replace the points here</label>
        <button type="button" class="pb-btn primary small" :disabled="!csv.trim()" @click="readCsv">Read it</button>
      </div>
      <p v-if="csvProblem" class="problem">{{ csvProblem }}</p>
    </div>

    <div v-if="points.length" class="scroll">
      <table>
        <thead>
          <tr>
            <th scope="col" class="w-name">Name</th><th scope="col" class="w-src">Source</th><th scope="col" class="w-type">Type</th>
            <th scope="col" class="w-acc">Access</th><th scope="col" class="w-num">Min</th><th scope="col" class="w-num">Max</th><th scope="col" class="w-unit">Unit</th><th scope="col" />
          </tr>
        </thead>
        <tbody>
          <template v-for="(p, i) in points" :key="i">
            <tr>
              <td><input class="cell" :value="p.name" aria-label="Name" spellcheck="false" @change="field(i, 'name', ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="cell" :value="p.source" :title="p.source" aria-label="Source" :placeholder="hint.example" spellcheck="false" @change="field(i, 'source', ($event.target as HTMLInputElement).value)" /></td>
              <td>
                <select class="cell" :value="p.type ?? ''" aria-label="Type" @change="field(i, 'type', ($event.target as HTMLSelectElement).value)">
                  <option value="">auto</option>
                  <option v-if="p.type && !TYPES.includes(p.type)" :value="p.type">{{ p.type }}</option>
                  <option v-for="t in TYPES" :key="t" :value="t">{{ t }}</option>
                </select>
              </td>
              <td>
                <select class="cell" :value="accessOf(p.access)" aria-label="Access" :disabled="readOnly && accessOf(p.access) === ''" :title="readOnly ? (protocol === 'iec61850-goose' ? 'GOOSE is only listened to' : 'M-Bus meters are only read') : undefined" @change="field(i, 'access', ($event.target as HTMLSelectElement).value)">
                  <option value="">read</option>
                  <option v-if="!['', ...ACCESS].includes(accessOf(p.access))" :value="accessOf(p.access)">{{ p.access }}</option>
                  <option v-for="a in ACCESS.slice(1)" :key="a" :value="a">{{ a }}</option>
                </select>
              </td>
              <td><input class="cell" :value="num(p.range?.[0])" aria-label="Lowest value" inputmode="decimal" @change="setRange(i, 0, ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="cell" :value="num(p.range?.[1])" aria-label="Highest value" inputmode="decimal" @change="setRange(i, 1, ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="cell" :value="p.unit ?? ''" aria-label="Unit" @change="field(i, 'unit', ($event.target as HTMLInputElement).value)" /></td>
              <td class="end">
                <button type="button" class="pb-btn quiet small" :aria-expanded="open === i" :aria-label="`More about ${p.name}`" @click="open = open === i ? null : i">More</button>
                <button type="button" class="pb-btn quiet small" :aria-label="`Remove ${p.name}`" @click="remove(i)">Remove</button>
              </td>
            </tr>
            <tr v-if="open === i" class="more">
              <td colspan="8">
                <div class="fields">
                  <label><span>Address under the device</span><input class="cell" :value="p.address ?? ''" :placeholder="p.name" spellcheck="false" @change="field(i, 'address', ($event.target as HTMLInputElement).value)" /></label>
                  <label v-if="modbus"><span>Byte order</span>
                    <select class="cell" :value="p.order ?? ''" @change="field(i, 'order', ($event.target as HTMLSelectElement).value)">
                      <option value="">ABCD</option>
                      <option v-for="o in ORDERS.slice(1)" :key="o" :value="o">{{ o }}</option>
                    </select>
                  </label>
                  <label v-if="p.type === 'string' && !typed"><span>{{ protocol === 's7' ? 'Characters' : 'Length in bytes' }}</span><input class="cell" :value="num(p.length)" inputmode="numeric" @change="field(i, 'length', ($event.target as HTMLInputElement).value, true)" /></label>
                  <label><span>Gain</span><input class="cell" :value="num(scaleOf(p)?.gain)" placeholder="1" inputmode="decimal" @change="setScale(i, 'gain', ($event.target as HTMLInputElement).value)" /></label>
                  <label><span>Offset</span><input class="cell" :value="num(scaleOf(p)?.offset)" placeholder="0" inputmode="decimal" @change="setScale(i, 'offset', ($event.target as HTMLInputElement).value)" /></label>
                  <label><span>Ignore changes under</span><input class="cell" :value="p.deadband === undefined ? '' : String(p.deadband)" placeholder="0" @change="field(i, 'deadband', ($event.target as HTMLInputElement).value, true)" /></label>
                  <label class="wide"><span>Description</span><input class="cell" :value="p.description ?? ''" @change="field(i, 'description', ($event.target as HTMLInputElement).value)" /></label>
                </div>
              </td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
    <p v-else class="empty">No points yet. {{ canBrowse ? `Browse the ${noun}, add one,` : 'Add one,' }} or paste a tag list.</p>
    <div class="tools">
      <button type="button" class="pb-btn small" @click="add">Add a point</button>
      <small v-if="points.length">A range lets a cable scale to the point: a fader's travel becomes 0 to 250 for a setpoint of 0 to 250.</small>
    </div>
  </div>
</template>

<style scoped>
.points { display: flex; flex-direction: column; gap: var(--sp2); }
.head { display: flex; gap: var(--sp3); align-items: flex-start; }
.head > div:first-child { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.head b { font: 700 13px/1.3 var(--font-body); color: var(--ink); }
small { font: 500 12px/1.4 var(--font-body); color: var(--pencil); }
.tools { display: flex; align-items: center; gap: var(--sp2); flex-wrap: wrap; }
.file { cursor: pointer; }
.check { display: flex; align-items: center; gap: var(--sp1); font: 500 12px/1 var(--font-body); color: var(--graphite); }
.paste { display: flex; flex-direction: column; gap: var(--sp2); padding: var(--sp3); border: 1.5px solid var(--rule); border-radius: var(--r-ctl); background: var(--paper); }
.scroll { overflow-x: auto; border: 1.5px solid var(--rule); border-radius: var(--r-ctl); background: var(--leaf); }
table { width: 100%; border-collapse: collapse; table-layout: fixed; min-width: 640px; }
th { padding: 5px 6px; text-align: left; background: var(--leaf-shade); font: 700 11px/1.3 var(--font-body); color: var(--graphite); }
td { padding: 3px 4px; border-top: 1px solid var(--seam); vertical-align: middle; }
.w-name { width: 18%; }
.w-src { width: 22%; }
.w-type { width: 13%; }
.w-acc { width: 13%; }
.w-num { width: 8%; }
.w-unit { width: 8%; }
.cell {
  width: 100%; min-width: 0; height: 28px; padding: 0 6px;
  border: 1.5px solid transparent; border-radius: var(--r-sm);
  background: transparent; color: var(--ink); font: 500 12px/1 var(--font-code);
}
.cell:hover { border-color: var(--seam); }
.cell:focus { outline: none; border-color: var(--verdigris); background: var(--leaf); box-shadow: 0 0 0 3px var(--verdigris-wash); }
select.cell { padding-right: 0; }
.end { white-space: nowrap; text-align: right; }
.more td { background: var(--paper); }
.fields { display: flex; flex-wrap: wrap; gap: var(--sp2) var(--sp3); padding: var(--sp2); }
.fields label { display: flex; flex-direction: column; gap: 2px; width: 120px; }
.fields label.wide { flex: 1; min-width: 200px; }
.fields span { font: 600 11px/1.3 var(--font-body); color: var(--graphite); }
.fields .cell { border-color: var(--rule); background: var(--leaf); }
.empty { margin: 0; padding: var(--sp3); border: 1.5px dashed var(--rule); border-radius: var(--r-ctl); font: 500 13px/1.4 var(--font-body); color: var(--pencil); }
.problem { margin: 0; padding: var(--sp2) var(--sp3); border-radius: var(--r-ctl); background: var(--ember-wash); color: var(--ember); font: 600 13px/1.4 var(--font-body); }
</style>

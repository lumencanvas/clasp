<script setup lang="ts">
// The points of an industrial bridge as a table: one row a point, with a
// CSV paste-in for a tag list from PLC software or a spreadsheet, and a
// CSV download to edit it there. The relay checks the result as you go;
// a point its check names is marked. A device that describes itself (an
// OPC UA server) can be looked through for points to add.
import { computed, ref } from 'vue'
import { pointFrom, type Found } from '../lib/browse'
import type { HostedBridge } from '../lib/bridges'
import { ACCESS, ORDERS, TYPES, namedPoint, pointsFromCsv, pointsToCsv, accessOf, type PointConfig } from '../lib/points'
import NodeBrowser from './NodeBrowser.vue'

// `browse` is the bridge to look through with, null until it has an
// address, and left out for a protocol whose devices say nothing.
const props = defineProps<{ modelValue: PointConfig[] | undefined; problem: string; groups: string[]; protocol: string; browse?: HostedBridge | null }>()
const emit = defineEmits<{ 'update:modelValue': [points: PointConfig[]] }>()

const points = computed(() => props.modelValue ?? [])
// OPC UA, Logix, ADS and BACnet values come typed from the device: no
// byte order, no string length, and a node id, a tag's or symbol's name or
// an object for a source.
const logix = computed(() => props.protocol === 'logix')
const ads = computed(() => props.protocol === 'ads')
const iec61850 = computed(() => props.protocol === 'iec61850')
// GOOSE members are by place; their values say their types.
const goose = computed(() => props.protocol === 'iec61850-goose')
const bacnet = computed(() => props.protocol === 'bacnet')
// An M-Bus meter's records come with their own encoding and unit: the
// gateway turns each quantity into one unit, or the point's.
const mbus = computed(() => props.protocol === 'mbus')
// CANopen objects are little endian, typed by the node's EDS file, the
// point, or their size.
const canopen = computed(() => props.protocol === 'canopen')
const typed = computed(() => props.protocol === 'opcua' || logix.value || ads.value || bacnet.value || iec61850.value || goose.value)
// What the device is called: an OPC UA server, a Logix controller, a
// TwinCAT PLC, a BACnet device, an IEC 61850 IED.
const device = computed(() => (canopen.value || goose.value ? 'network' : mbus.value ? 'bus' : logix.value ? 'controller' : iec61850.value ? 'IED' : ads.value ? 'PLC' : bacnet.value ? 'device' : 'server'))
// S7 values are big endian, as S7 CPUs hold them, and MELSEC and Omron
// values low word first, as their CPUs hold them: no byte order either.
const s7 = computed(() => props.protocol === 's7')
const melsec = computed(() => props.protocol === 'melsec')
const fins = computed(() => props.protocol === 'fins')
// A KNX value's layout is its datapoint type's.
const knx = computed(() => props.protocol === 'knx')
// An IEC 104 value is typed by its station, and a command by its kind.
const iec104 = computed(() => props.protocol === 'iec104')
// A CAN signal's layout and byte order are the DBC file's.
const can = computed(() => props.protocol === 'can')
const j1939 = computed(() => props.protocol === 'j1939')
const ordered = computed(() => !typed.value && !s7.value && !melsec.value && !fins.value && !knx.value && !iec104.value && !can.value && !j1939.value && !mbus.value && !canopen.value)
const sourceHint = computed(() =>
  canopen.value
    ? "the node (1 to 127), then the object's index in hex: 5 6041, or 5 6000.1 for subindex 1. With the node's EDS file loaded, its name will do: 5 Statusword. An object a PDO carries comes from the PDO as the node sends it, and is read with SDO when the PDO has not come; add sdo to always read it with SDO. Without an EDS file or a type, a value is unsigned, as long as the node sends it. 5 state is the node's NMT state, from its heartbeat; written, it is an NMT command (operational, stopped, pre-operational, reset). 5 emcy is its last emergency."
    : mbus.value
    ? "the meter, then its record: 5 energy for the meter at primary address 5, or 12345678 energy by the number printed on it (its secondary address, for a bus whose meters all sit at 0). A record is named as the meter sends it: energy, volume, power, flow temperature, return temperature, volume storage 1 for the value it stored on the last due date, power maximum, energy tariff 2. Or record 3 for the fourth record as sent, status for the meter's error bits, meter for who it is. Energy comes in kWh, volume in m³, power in kW, temperatures in °C, whatever the meter sends; give a unit, MWh or GJ, for another. A meter that reports an error makes its values uncertain. Meters are read only."
    : j1939.value
    ? "a signal of the DBC file, EEC1.EngineSpeed, heard from any node, or from one: EEC1.EngineSpeed from 0. Add request for a message sent only when asked, such as engine hours; the gateway asks every so often. A parameter group written out: 61444 24|16@1+ (0.125,0). Or one the gateway reads itself: DM1 (active trouble codes and lamps, by node), DM2 (previous ones), VIN, nodes (each node's NAME). A value the node sends as not available is bad, not a number."
    : can.value
    ? 'a signal of the DBC file, Message.Signal (EngineData.EngineSpeed, or 0x100.EngineSpeed by its frame), or one written out as a DBC does: 0x123 8|16@1- (0.1,0) is 16 bits from bit 8, Intel order, signed, a tenth a step. With a DBC file and no points, every signal is one. A write sends the message once, with its other signals as last heard.'
    : iec104.value
    ? "an information object address, 4001, or 2/4001 under another station's common address. Its type is the station's: a single or double point is on or off, a measurement a number, a counter a whole number. A point that is written names its command after the address: 5001 single, 5002 double, 5003 step, 6001 float, scaled or normalized, bits; add sbo to select before operate, as most breakers ask."
    : knx.value
    ? 'a group address and its datapoint type, as ETS shows them: 1/2/3 9.001 or 1/2/3 DPST-9-1, 1/234 or 4660 for other address styles. A switch, 1.001, may leave the type off if the point is a bool. Values are as ETS shows them: a temperature in degrees, a 5.001 dimmer in percent. Paste an ETS group address export (CSV) to take them all.'
    : bacnet.value
    ? 'an object, as building tools write it: AV3, analog-value:3, BO1; a property after a dot, AI1.units, else its present value. An analog value is a number, a binary one on or off, a multi-state one its state from 1.'
    : goose.value
    ? 'a member of the data set a GOOSE control block sends, by its place: LD0/LLN0$GO$gcbTrip[0] for the first, [0.1] for a part of a structured member (a whole data object is a structure of its attributes), with q[2] after it for the member holding its quality. Browse the network for the streams heard, or load the station\'s SCD as the SCL file and leave the points empty to have every member named. Read only.'
    : iec61850.value
    ? "an object reference with its functional constraint, as IED Configurator and the SCL file write it: LD0/MMXU1.TotW.mag.f[MX] for a measurement, LD0/XCBR1.Pos.stVal[ST] for a position (0 to 3: intermediate, off, on, bad), LD0/PTOC1.StrVal.setMag.f[SP] for a setting; or the MMS name the IED lists, LD0/MMXU1$MX$TotW$mag$f. A whole data object, LD0/MMXU1.TotW[MX], reads as a map of its parts. Type is optional: the IED says it, and a status or measurement carries its quality. LD0/CSWI1.Pos[CO], with access write, is a control, operated as its ctlModel says."
    : ads.value
    ? "a symbol's name as TwinCAT writes it: MAIN.fTemp, GVL.aSpeeds[2] for an element, MAIN.stMotor.fAmps for a member; a whole array of numbers reads as a list. Type is optional: the PLC says it. Or an index group and offset, 0x4020:10, with a type."
    : logix.value
    ? "a tag's name as Studio 5000 writes it: Line_Speed, Pump.Amps for a member, Recipe[3] for an element, Program:MainProgram.Step for a program's tag, Status.3 for one bit. Type is optional: the controller says it."
    : typed.value
    ? 'a node id: ns=2;s=Line1.Temp, i=2258, or nsu=urn:plant;s=Temp to name the namespace by URI. Type is optional: the server says it.'
    : fins.value
    ? 'an address as CX-Programmer writes it: D100, W10.03 for one bit, 0.01 for a CIO bit, H5, A448, E0_100 for an extended memory bank, T5 or C3 for a timer or counter (a bool for its flag). A word is a 16-bit type, or a 32-bit one across two words, low word first.'
    : melsec.value
    ? 'a device as GX Works writes it: D100, M0, X1F (hex), ZR1200, TN5, D100.F for one bit of a word. A bit device is a bool; a word device a 16-bit type, or a 32-bit one across two words, low word first. A string runs two characters to a word.'
    : s7.value
      ? 'an S7 address as STEP 7 writes it: DB1.DBD4, DB1.DBX0.1 for a bit, MW10, IW2, PQW256 (only written), T5. Its size letter fits the type: W for an int, D for a real or dint, B for a byte, and for a string the byte it starts at.'
      : '40001, hr:0, coil:5, 40001.3 for one bit, 40001@2 for unit 2.',
)
const sourceExample = computed(() => (canopen.value ? '5 6041' : mbus.value ? '5 energy' : j1939.value ? 'EEC1.EngineSpeed from 0' : can.value ? 'EngineData.EngineSpeed' : iec104.value ? '4001' : knx.value ? '1/2/3 9.001' : bacnet.value ? 'AV3' : goose.value ? 'LD0/LLN0$GO$gcbTrip[1]q[2]' : iec61850.value ? 'LD0/MMXU1.TotW.mag.f[MX]' : ads.value ? 'MAIN.fTemp' : logix.value ? 'Line_Speed' : typed.value ? 'ns=2;s=Temp' : s7.value ? 'DB1.DBD0' : melsec.value || fins.value ? 'D100' : '40001'))
const csvExample = computed(() =>
  canopen.value ? 'name,source,type,access\nstatus,5 6041,uint16,read\noutputs,5 6200.1,uint8,readwrite\ntemp,5 6401.1,int16,read\nstate,5 state,,read' : mbus.value ? 'name,source,unit\nheat,5 energy,kWh\nheat_last_year,5 energy storage 1,MWh\nsupply,5 flow temperature,\nwater,12345678 volume,m³' : j1939.value ? 'name,source,access\nrpm,EEC1.EngineSpeed from 0,read\nhours,HOURS.EngineTotalHours from 0 request,read\nfaults,DM1,read' : can.value ? 'name,source,access\nrpm,EngineData.EngineSpeed,read\ngear,EngineData.Gear,readwrite' : iec104.value ? 'name,source,access\nbreaker,100,read\ntrip,5000 single sbo,write' : knx.value ? 'name,source,access\nlamp,1/1/1 1.001,readwrite\ntemp,3/0/1 9.001,read' : bacnet.value ? 'name,source,unit\nsetpoint,AV3,C' : goose.value ? 'name,source\ntrip,LD0/LLN0$GO$gcbTrip[0.0]q[0.1]\nbreaker,LD0/LLN0$GO$gcbTrip[1]q[2]' : iec61850.value ? 'name,source,access,unit\npower,LD0/MMXU1.TotW.mag.f[MX],read,W\nbreaker,LD0/XCBR1.Pos.stVal[ST],read,\nclose,LD0/CSWI1.Pos[CO],write,' : ads.value ? 'name,source,unit\ntemp,MAIN.fTemp,C' : logix.value ? 'name,source,unit\nspeed,Line_Speed,m/min' : typed.value ? 'name,source,unit\ntemp,ns=2;s=Line1.Temp,C' : s7.value ? 'name,source,type,unit\ntemp,DB1.DBD0,real,C' : melsec.value || fins.value ? 'name,source,type,unit\ntemp,D100,float32,C' : 'name,source,type,unit\ntemp,40001,float32,C',
)
const columns = computed(() => (ordered.value ? 12 : 11))
const flagged = computed(() => namedPoint(props.problem))
const open = ref<number | null>(null)
const pasting = ref(false)
const csv = ref('')
const csvProblem = ref('')
const replace = ref(true)
const browsing = ref(false)
const sources = computed(() => points.value.map((p) => p.source))

function addFound(found: Found[]) {
  const taken = new Set(points.value.map((p) => p.name))
  emit('update:modelValue', [...points.value, ...found.map((f) => pointFrom(f, taken))])
}

function update(i: number, change: (p: PointConfig) => void) {
  const next = points.value.map((p) => ({ ...p }))
  change(next[i])
  emit('update:modelValue', next)
}

/** Set field `key` of point `i`, leaving it out when emptied. */
function field(i: number, key: keyof PointConfig, raw: string, numeric = false) {
  update(i, (p) => {
    const rec = p as unknown as Record<string, unknown>
    if (raw.trim() === '') delete rec[key]
    else rec[key] = numeric && Number.isFinite(Number(raw)) ? Number(raw) : raw.trim()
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

function setRange(i: number, end: 0 | 1, raw: string) {
  update(i, (p) => {
    const r: [number | undefined, number | undefined] = [p.range?.[0], p.range?.[1]]
    r[end] = raw.trim() === '' || !Number.isFinite(Number(raw)) ? undefined : Number(raw)
    if (r[0] === undefined && r[1] === undefined) delete p.range
    else p.range = [r[0] ?? 0, r[1] ?? 0]
  })
}

function deadband(i: number, raw: string) {
  update(i, (p) => {
    const v = raw.trim()
    if (!v) delete p.deadband
    else p.deadband = Number.isFinite(Number(v)) ? Number(v) : v
  })
}

function add() {
  const taken = new Set(points.value.map((p) => p.name))
  let n = points.value.length + 1
  while (taken.has(`point${n}`)) n++
  emit('update:modelValue', [...points.value, { name: `point${n}`, source: '' }])
  open.value = null
}

function remove(i: number) {
  emit('update:modelValue', points.value.filter((_, j) => j !== i))
  open.value = null
}

function readCsv() {
  try {
    const read = pointsFromCsv(csv.value)
    emit('update:modelValue', replace.value ? read : [...points.value, ...read])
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

function download() {
  const blob = new Blob([pointsToCsv(points.value)], { type: 'text/csv' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = 'points.csv'
  a.click()
  URL.revokeObjectURL(a.href)
}

const num = (v: number | undefined) => (v === undefined ? '' : String(v))
</script>

<template>
  <div class="stack" style="gap: 8px">
    <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
      <span class="dim" style="font-size: 12px">Points: each a param under the namespace, read from <b>source</b>, {{ sourceHint }}</span>
      <div class="row" style="gap: 6px">
        <button v-if="browse !== undefined" type="button" class="btn sm" :disabled="!browse" :title="browse ? undefined : mbus ? 'Give the serial port or gateway first' : canopen ? 'Give the adapter first' : goose ? 'Give the interface or a capture first' : logix || ads || bacnet || iec61850 ? `Give the ${device}'s address first` : 'Give the server\'s URL first'" :aria-expanded="browsing" @click="browsing = !browsing">Browse the {{ device }}</button>
        <button type="button" class="btn sm" @click="pasting = !pasting">{{ pasting ? 'Close' : 'Paste CSV' }}</button>
        <button v-if="points.length" type="button" class="btn sm" @click="download">Download CSV</button>
      </div>
    </div>

    <NodeBrowser v-if="browsing && browse" :bridge="browse" :have="sources" :device="device" @add="addFound" @close="browsing = false" />

    <div v-if="pasting" class="card stack" style="gap: 8px; padding: 12px">
      <span class="dim" style="font-size: 12px">First row names the columns: name, source, and any of address, type, length, order, gain, offset, deadband, unit, min, max, access, group, arm, description. Commas, semicolons or tabs.<template v-if="s7"> A TIA Portal tag table reads as it is: exported and saved as CSV, or its rows copied from a spreadsheet with the header row.</template><template v-if="logix"> A Studio 5000 tag export reads as it is: each tag of a value becomes a point, and structures and arrays are left out (browse the controller for their members).</template></span>
      <textarea v-model="csv" class="in m" rows="6" spellcheck="false" aria-label="Points as CSV" :placeholder="csvExample" />
      <div class="row" style="gap: 8px; flex-wrap: wrap">
        <label class="btn sm" style="cursor: pointer">Load a file<input type="file" accept=".csv,text/csv,text/plain" hidden @change="loadFile" /></label>
        <label class="row" style="gap: 4px; font-size: 12px"><input v-model="replace" type="checkbox" /> Replace the points here</label>
        <button type="button" class="btn sm p" :disabled="!csv.trim()" @click="readCsv">Read CSV</button>
      </div>
      <p v-if="csvProblem" class="error" style="margin: 0">{{ csvProblem }}</p>
    </div>

    <div style="overflow-x: auto">
      <table class="t pts" style="min-width: 1080px">
        <colgroup>
          <col style="width: 12%" /><col :style="{ width: typed ? '17%' : '9%' }" /><col style="width: 10%" /><col v-if="ordered" style="width: 8%" /><col style="width: 10%" />
          <col style="width: 6%" /><col style="width: 6%" /><col style="width: 6%" /><col style="width: 6%" /><col style="width: 7%" /><col style="width: 9%" /><col />
        </colgroup>
        <thead>
          <tr>
            <th scope="col">Name</th><th scope="col">Source</th><th scope="col">Type</th><th v-if="ordered" scope="col">Order</th><th scope="col">Access</th>
            <th scope="col">Unit</th><th scope="col">Gain</th><th scope="col">Min</th><th scope="col">Max</th><th scope="col">Deadband</th><th scope="col">Group</th><th scope="col" />
          </tr>
        </thead>
        <tbody>
          <template v-for="(p, i) in points" :key="i">
            <tr :class="{ flagged: flagged === p.name }">
              <td><input class="in m" :value="p.name" aria-label="Name" spellcheck="false" @change="field(i, 'name', ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="in m" :value="p.source" aria-label="Source" :placeholder="sourceExample" spellcheck="false" @change="field(i, 'source', ($event.target as HTMLInputElement).value)" /></td>
              <td>
                <select class="in m" :value="p.type ?? ''" aria-label="Type" @change="field(i, 'type', ($event.target as HTMLSelectElement).value)">
                  <option value="">{{ typed ? `${device}'s` : 'auto' }}</option>
                  <option v-if="p.type && !TYPES.includes(p.type)" :value="p.type">{{ p.type }}</option>
                  <option v-for="t in TYPES" :key="t" :value="t">{{ t }}</option>
                </select>
              </td>
              <td v-if="ordered">
                <select class="in m" :value="p.order ?? ''" aria-label="Byte order" @change="field(i, 'order', ($event.target as HTMLSelectElement).value)">
                  <option value="">ABCD</option>
                  <option v-for="o in ORDERS.slice(1)" :key="o" :value="o">{{ o }}</option>
                </select>
              </td>
              <td>
                <select class="in m" :value="accessOf(p.access)" aria-label="Access" @change="field(i, 'access', ($event.target as HTMLSelectElement).value)">
                  <option value="">read</option>
                  <option v-if="!['', ...ACCESS].includes(accessOf(p.access))" :value="accessOf(p.access)">{{ p.access }}</option>
                  <option v-for="a in ACCESS.slice(1)" :key="a" :value="a">{{ a }}</option>
                </select>
              </td>
              <td><input class="in m" :value="p.unit ?? ''" aria-label="Unit" @change="field(i, 'unit', ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="in m" :value="num(scaleOf(p)?.gain)" :placeholder="p.scale && 'raw' in p.scale ? 'map' : '1'" aria-label="Gain" inputmode="decimal" @change="setScale(i, 'gain', ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="in m" :value="num(p.range?.[0])" aria-label="Lowest value" inputmode="decimal" @change="setRange(i, 0, ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="in m" :value="num(p.range?.[1])" aria-label="Highest value" inputmode="decimal" @change="setRange(i, 1, ($event.target as HTMLInputElement).value)" /></td>
              <td><input class="in m" :value="p.deadband === undefined ? '' : String(p.deadband)" aria-label="Deadband" placeholder="0" @change="deadband(i, ($event.target as HTMLInputElement).value)" /></td>
              <td>
                <select class="in m" :value="p.group ?? ''" aria-label="Poll group" @change="field(i, 'group', ($event.target as HTMLSelectElement).value)">
                  <option value="">default</option>
                  <option v-for="g in groups" :key="g" :value="g">{{ g }}</option>
                  <option v-if="p.group && !groups.includes(p.group)" :value="p.group">{{ p.group }} (no such group)</option>
                </select>
              </td>
              <td style="white-space: nowrap; text-align: right">
                <button type="button" class="btn sm" :aria-expanded="open === i" @click="open = open === i ? null : i">More</button>
                <button type="button" class="btn sm" :aria-label="`Remove ${p.name}`" @click="remove(i)">Remove</button>
              </td>
            </tr>
            <tr v-if="open === i" class="more">
              <td :colspan="columns">
                <div class="row" style="gap: 10px; flex-wrap: wrap">
                  <label class="stack" style="gap: 2px"><span class="dim" style="font-size: 11px">Address under the namespace</span><input class="in m" :value="p.address ?? ''" :placeholder="p.name" spellcheck="false" @change="field(i, 'address', ($event.target as HTMLInputElement).value)" /></label>
                  <label class="stack" style="gap: 2px"><span class="dim" style="font-size: 11px">Offset</span><input class="in m" style="width: 90px" :value="num(scaleOf(p)?.offset)" inputmode="decimal" placeholder="0" @change="setScale(i, 'offset', ($event.target as HTMLInputElement).value)" /></label>
                  <label v-if="p.type === 'string' && !typed" class="stack" style="gap: 2px"><span class="dim" style="font-size: 11px">{{ s7 ? 'Characters, as STRING[n]' : 'Length in bytes' }}</span><input class="in m" style="width: 90px" :value="num(p.length)" inputmode="numeric" @change="field(i, 'length', ($event.target as HTMLInputElement).value, true)" /></label>
                  <label v-if="p.access === 'write' || p.access === 'readwrite'" class="stack" style="gap: 2px"><span class="dim" style="font-size: 11px">Arm first, seconds</span><input class="in m" style="width: 90px" :value="num(p.arm)" inputmode="decimal" placeholder="no" @change="field(i, 'arm', ($event.target as HTMLInputElement).value, true)" /></label>
                  <label class="stack" style="gap: 2px; flex: 1; min-width: 220px"><span class="dim" style="font-size: 11px">Description</span><input class="in" :value="p.description ?? ''" @change="field(i, 'description', ($event.target as HTMLInputElement).value)" /></label>
                </div>
              </td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
    <div v-if="!points.length" class="dim" style="font-size: 12px">No points yet. {{ browse !== undefined ? `Browse the ${device}, add one,` : 'Add one,' }} or paste a CSV.</div>
    <button type="button" class="btn sm" style="align-self: flex-start" @click="add">Add a point</button>
  </div>
</template>

<style scoped>
.pts td { padding: 4px 6px; }
.pts .in { width: 100%; min-width: 0; padding: 4px 6px; font-size: 12px; }
.pts select.in { padding-right: 2px; }
.pts tr.flagged td { background: var(--badbg); }
.pts tr.more td { background: var(--warm, transparent); }
</style>

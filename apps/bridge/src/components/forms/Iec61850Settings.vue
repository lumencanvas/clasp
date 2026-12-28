<script setup lang="ts">
// IEC 61850's own settings, for the industrial form: points from the
// IED's SCL file, the report control blocks to enable (their data sets'
// points then come on change, the rest are read every interval), and who
// and where a control says it comes from, which the IED checks against
// the bay's local or remote switch. With `more`, what goes under More
// settings: the checks a control asks for, how long an operation may
// take, the setting group a setting write edits, and how the IED is
// addressed (its ACSE password and OSI selectors), the logs read and the
// directory watched for files.
import { ref } from 'vue'
import type { PointConfig } from '../../lib/points'
import { addressingFrom, mergeSclPoints, sclSaid } from '../../lib/scl'

const props = defineProps<{ device: Record<string, unknown>; points: PointConfig[]; more?: boolean }>()
const emit = defineEmits<{
  patch: [device: Record<string, unknown>]
  set: [key: string, value: string | number | boolean | undefined, numeric?: boolean]
  load: [change: { points: PointConfig[]; device: Record<string, unknown> }]
}>()

const ied = ref('')
const said = ref('')
const problem = ref('')

/** An SCL file, read by the bridge service into the points table. */
async function loadScl(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  said.value = ''
  problem.value = ''
  const read = window.clasp?.sclPoints
  if (!read) {
    problem.value = 'Reading an SCL file needs the desktop app.'
    return
  }
  const answer = await read(await file.text(), ied.value.trim() || undefined)
  if (!answer.success) {
    problem.value = answer.error
    return
  }
  // One change, so the points and the addressing do not undo each other.
  emit('load', { points: mergeSclPoints(props.points, answer.points), device: addressingFrom(props.device, answer.options) })
  said.value = sclSaid(file.name, answer.points)
}

const shown = (key: string) => (props.device[key] === undefined ? '' : String(props.device[key]))

/** A list of control blocks as typed (reports, logs): one a line, or commas. */
function listText(key: string): string {
  const v = props.device[key]
  return Array.isArray(v) ? v.join('\n') : typeof v === 'string' ? v : ''
}
function setList(key: string, text: string) {
  const names = text.split(/[\n,]/).map((n) => n.trim()).filter(Boolean)
  const next = { ...props.device }
  if (names.length) next[key] = names
  else delete next[key]
  emit('patch', next)
}

const ORIGINS = ['remote', 'station', 'bay', 'maintenance', 'automatic-remote', 'automatic-station', 'automatic-bay']
const CHECKS = ['interlock', 'synchrocheck', 'both', 'none']
const SELECTORS = [
  { key: 'psel', label: 'Presentation selector', hint: '00000001' },
  { key: 'ssel', label: 'Session selector', hint: '0001' },
  { key: 'tsel', label: 'Transport selector', hint: '0001' },
  { key: 'ap_title', label: 'AP title', hint: '1.1.1.999.1' },
  { key: 'ae_qualifier', label: 'AE qualifier', hint: '12' },
]
</script>

<template>
  <template v-if="more">
    <div class="form-group">
      <label class="form-label" for="ind-logs">Logs</label>
      <textarea id="ind-logs" class="input" rows="2" spellcheck="false" placeholder="LD0/LLN0$LG$lcbEvents" :value="listText('logs')" @change="setList('logs', ($event.target as HTMLTextAreaElement).value)" />
      <p class="form-hint">Log control blocks to read, one a line. Each entry the IED logs comes as an event at the address prefix's _log/ and the block's name, with the time the IED gave it, why it was logged and the values; what was logged while this was away comes when it is back.</p>
    </div>
    <div class="form-group">
      <label class="form-label" for="ind-logfrom">Read a log first from</label>
      <select id="ind-logfrom" class="select" :value="shown('log_from') || 'now'" @change="emit('set', 'log_from', ($event.target as HTMLSelectElement).value === 'now' ? undefined : ($event.target as HTMLSelectElement).value)">
        <option value="now">what is logged from now on</option>
        <option value="oldest">its oldest entry</option>
      </select>
    </div>
    <div class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-files">Watch the IED's directory</label>
        <input id="ind-files" class="input" spellcheck="false" placeholder="COMTRADE, or / for all" :value="shown('files')" @input="emit('set', 'files', ($event.target as HTMLInputElement).value)" />
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-filesto">Save its files in</label>
        <input id="ind-filesto" class="input" spellcheck="false" placeholder="only say them" :value="shown('files_to')" @input="emit('set', 'files_to', ($event.target as HTMLInputElement).value)" />
      </div>
    </div>
    <p class="form-hint">Each file that appears, such as the disturbance record a relay writes when it trips, comes as an event at the address prefix's _files with its name, size and time, and is saved in the folder on this machine when one is given. Files already there are left unless "Take the files" says otherwise.</p>
    <div class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-filesfrom">Take the files</label>
        <select id="ind-filesfrom" class="select" :value="shown('files_from') || 'now'" @change="emit('set', 'files_from', ($event.target as HTMLSelectElement).value === 'now' ? undefined : ($event.target as HTMLSelectElement).value)">
          <option value="now">that appear from now on</option>
          <option value="oldest">already there too</option>
        </select>
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-filesevery">List it every (ms)</label>
        <input id="ind-filesevery" class="input" inputmode="numeric" placeholder="10000" :value="shown('files_every_ms')" @input="emit('set', 'files_every_ms', ($event.target as HTMLInputElement).value, true)" />
      </div>
    </div>
    <div class="pair">
      <div class="form-group">
        <label class="form-label" for="ind-check">Controls ask to check</label>
        <select id="ind-check" class="select" :value="shown('check') || 'interlock'" @change="emit('set', 'check', ($event.target as HTMLSelectElement).value === 'interlock' ? undefined : ($event.target as HTMLSelectElement).value)">
          <option v-for="c in CHECKS" :key="c" :value="c">{{ c }}</option>
        </select>
      </div>
      <div class="form-group">
        <label class="form-label" for="ind-optime">Operation may take, ms</label>
        <input id="ind-optime" class="input" inputmode="numeric" placeholder="30000" :value="shown('operate_timeout_ms')" @input="emit('set', 'operate_timeout_ms', ($event.target as HTMLInputElement).value, true)" />
      </div>
    </div>
    <p class="form-hint below">An IED asked to check interlocking refuses a control the interlock forbids. Under enhanced security the IED says when an operation has ended; a motor driven switch can take many seconds to.</p>
    <div class="form-group">
      <label class="form-label" for="ind-sg">Setting group written</label>
      <input id="ind-sg" class="input" inputmode="numeric" placeholder="the one in force" :value="shown('setting_group')" @input="emit('set', 'setting_group', ($event.target as HTMLInputElement).value, true)" />
      <p class="form-hint">A write to a grouped setting (SG or SE) is made in this group and confirmed at once. Put a group in force by writing LD0/LLN0.SGCB.ActSG[SP].</p>
    </div>
    <div class="form-group">
      <label class="form-label" for="ind-acse">ACSE password</label>
      <input id="ind-acse" class="input" type="password" autocomplete="new-password" placeholder="none" :value="shown('password')" @input="emit('set', 'password', ($event.target as HTMLInputElement).value)" />
    </div>
    <div class="pair">
      <div v-for="s in SELECTORS" :key="s.key" class="form-group">
        <label class="form-label" :for="'ind-' + s.key">{{ s.label }}</label>
        <input :id="'ind-' + s.key" class="input" spellcheck="false" :placeholder="s.hint" :value="shown(s.key)" @input="emit('set', s.key, ($event.target as HTMLInputElement).value)" />
      </div>
    </div>
    <p class="form-hint below">Most IEDs take the usual addressing. One that refuses the association may want the selectors its SCL file gives: loading the file fills them in.</p>
  </template>
  <template v-else>
  <div class="pair">
    <div class="form-group">
      <label class="form-label">SCL file</label>
      <label class="pb-btn small">Load an SCL file<input type="file" accept=".icd,.cid,.iid,.scd,.xml" style="display: none" @change="loadScl" /></label>
    </div>
    <div class="form-group">
      <label class="form-label" for="ind-ied">IED in the file</label>
      <input id="ind-ied" v-model="ied" class="input" placeholder="only one" spellcheck="false" />
    </div>
  </div>
  <p class="form-hint below">{{ said }} Loading the IED's ICD, CID or SCD puts its data sets' members and its controls, with their states, in the points; points already there keep what you set. Name the IED when the file has several.</p>
  <p v-if="problem" class="form-hint" style="color: var(--color-error)">{{ problem }}</p>
  <div class="form-group">
    <label class="form-label" for="ind-reports">Reports</label>
    <textarea id="ind-reports" class="input" rows="2" spellcheck="false" placeholder="LD0/LLN0$BR$brcb01" :value="listText('reports')" @change="setList('reports', ($event.target as HTMLTextAreaElement).value)" />
    <p class="form-hint">Report control blocks to enable, one a line, as browsing the IED's LLN0 shows them. The points their data sets carry are sent on change; a buffered one (BR) keeps what happened while the gateway was away. A block is taken by one client at a time: pick one no SCADA master uses. Empty: every point is read.</p>
  </div>
  <div class="pair">
    <div class="form-group">
      <label class="form-label" for="ind-origin">Controls come from</label>
      <select id="ind-origin" class="select" :value="shown('origin') || 'remote'" @change="emit('set', 'origin', ($event.target as HTMLSelectElement).value === 'remote' ? undefined : ($event.target as HTMLSelectElement).value)">
        <option v-for="o in ORIGINS" :key="o" :value="o">{{ o }}</option>
      </select>
    </div>
    <div class="form-group">
      <label class="form-label" for="ind-orident">Originator</label>
      <input id="ind-orident" class="input" placeholder="clasp" spellcheck="false" :value="shown('originator')" @input="emit('set', 'originator', ($event.target as HTMLInputElement).value)" />
    </div>
  </div>
  <p class="form-hint below">A bay switched to local takes no remote control. A control point names the object, LD0/CSWI1.Pos[CO], and is operated as its ctlModel says, select before operate among them; a refusal says the IED's reason.</p>
  </template>
</template>

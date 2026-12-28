<script setup lang="ts">
// IEC 61850's own settings, for the industrial form: the report control
// blocks to enable (their data sets' points then come on change, the rest
// are read every interval), and who and where a control says it comes
// from, which the IED checks against the bay's local or remote switch.
const props = defineProps<{ device: Record<string, unknown> }>()
const emit = defineEmits<{
  patch: [device: Record<string, unknown>]
  set: [key: string, value: string | number | boolean | undefined, numeric?: boolean]
}>()

const shown = (key: string) => (props.device[key] === undefined ? '' : String(props.device[key]))

/** The reports option as typed: one control block a line, or commas. */
function reportsText(): string {
  const v = props.device.reports
  return Array.isArray(v) ? v.join('\n') : typeof v === 'string' ? v : ''
}
function setReports(text: string) {
  const names = text.split(/[\n,]/).map((n) => n.trim()).filter(Boolean)
  const next = { ...props.device }
  if (names.length) next.reports = names
  else delete next.reports
  emit('patch', next)
}

const ORIGINS = ['remote', 'station', 'bay', 'maintenance', 'automatic-remote', 'automatic-station', 'automatic-bay']
</script>

<template>
  <div class="form-group">
    <label class="form-label" for="ind-reports">Reports</label>
    <textarea id="ind-reports" class="input" rows="2" spellcheck="false" placeholder="LD0/LLN0$BR$brcb01" :value="reportsText()" @change="setReports(($event.target as HTMLTextAreaElement).value)" />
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

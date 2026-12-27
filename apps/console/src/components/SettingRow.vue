<script setup lang="ts">
// One setting: its value now and where it comes from, and, for an admin,
// a field to change it. The change is only noted here; the page checks
// and applies all of them together.
import { computed, ref } from 'vue'
import { shown, sourceWords, type Change, type ConfigSetting, type Value } from '../lib/config'

const props = defineProps<{ s: ConfigSetting; change: Change | undefined; editable: boolean; focus: boolean }>()
const emit = defineEmits<{ change: [change: Change | undefined] }>()

const helpOpen = ref(false)
const pending = computed<Value | undefined>(() => (props.change && props.change !== 'reset' ? props.change.set : undefined))
const draft = computed<Value>(() => (pending.value !== undefined ? pending.value : props.s.value))
const numeric = computed(() => props.s.default !== null && /^\d+$/.test(props.s.default))
const locked = computed(() => !props.editable || props.s.fixed !== null)

function set(v: Value) {
  // Back to what is in force: nothing to change.
  if (!props.s.secret && JSON.stringify(v) === JSON.stringify(props.s.value)) emit('change', undefined)
  else emit('change', { set: v })
}

// Emptied: off, so its default applies.
function text(e: Event) {
  const v = (e.target as HTMLInputElement).value.trim()
  set(v === '' ? null : v)
}

function lines(e: Event) {
  const v = (e.target as HTMLTextAreaElement).value.split('\n').map((l) => l.trim()).filter(Boolean)
  set(v)
}

function secret(e: Event) {
  const v = (e.target as HTMLInputElement).value
  emit('change', v === '' ? undefined : { set: v })
}
</script>

<template>
  <div :id="`setting-${s.flag}`" class="setting" :class="{ focus, edited: change !== undefined }">
    <div class="stack" style="gap: 2px; flex: 1 1 260px; min-width: 0">
      <div class="row" style="gap: 8px; flex-wrap: wrap">
        <span style="font-weight: 600">{{ s.label || s.flag }}</span>
        <span class="pill" :class="s.source === 'console' ? 'teal' : ''" :title="s.source === 'environment' && s.env ? `From ${s.env}` : undefined">{{ sourceWords[s.source] }}</span>
        <span v-if="s.risky" class="pill warn" title="A change goes back unless you keep it">needs keeping</span>
      </div>
      <span class="m dim" style="font-size: 11px">{{ s.flag }}<template v-if="s.env"> . {{ s.env }}</template></span>
      <button v-if="s.help && s.help !== s.label" type="button" class="link dim" style="font-size: 12px; align-self: flex-start" :aria-expanded="helpOpen" @click="helpOpen = !helpOpen">{{ helpOpen ? 'Less' : 'What it does' }}</button>
      <p v-if="helpOpen" class="dim" style="margin: 0; font-size: 12px; white-space: pre-wrap">{{ s.help }}</p>
      <p v-if="s.fixed && editable" class="dim" style="margin: 0; font-size: 12px">{{ s.fixed }}</p>
    </div>

    <div class="stack" style="gap: 6px; flex: 1 1 240px; min-width: 0">
      <template v-if="locked">
        <span class="m" style="font-size: 13px; word-break: break-all" :style="{ fontWeight: s.source === 'default' ? 400 : 700 }">{{ shown(s) }}</span>
      </template>
      <template v-else-if="s.kind === 'switch'">
        <label class="row" style="gap: 8px">
          <input type="checkbox" :checked="draft === true" :aria-label="s.label || s.flag" @change="set(($event.target as HTMLInputElement).checked)" />
          <span class="m" style="font-size: 13px">{{ draft ? 'on' : 'off' }}</span>
        </label>
      </template>
      <template v-else-if="s.secret">
        <input class="in m" type="password" autocomplete="new-password" :placeholder="s.set ? 'set: type to replace it' : 'not set'" :aria-label="s.label || s.flag" @input="secret" />
        <button v-if="s.set" type="button" class="btn sm" style="align-self: flex-start" @click="emit('change', { set: null })">Turn off</button>
      </template>
      <template v-else-if="s.kind === 'one' && s.choices.length">
        <select class="in" :value="draft ?? ''" :aria-label="s.label || s.flag" @change="set(($event.target as HTMLSelectElement).value)">
          <option v-for="c in s.choices" :key="c" :value="c">{{ c }}</option>
        </select>
      </template>
      <template v-else-if="s.kind === 'one'">
        <input class="in m" :value="draft ?? ''" :inputmode="numeric ? 'numeric' : undefined" :placeholder="s.default ?? 'not set'" spellcheck="false" :aria-label="s.label || s.flag" @change="text" />
      </template>
      <template v-else>
        <textarea class="in m" rows="2" :value="Array.isArray(draft) ? draft.join('\n') : ''" placeholder="one per line" spellcheck="false" :aria-label="s.label || s.flag" @change="lines" />
      </template>
      <span v-if="s.saved !== undefined" class="dim" style="font-size: 12px">Saved here, not in force: <span class="m">{{ s.saved }}</span></span>
      <div v-if="!locked" class="row" style="gap: 8px">
        <span v-if="change === 'reset'" class="dim" style="font-size: 12px">Back to {{ s.default !== null ? `the command line or ${s.default}` : 'the command line' }}</span>
        <button v-if="change !== undefined" type="button" class="link" style="font-size: 12px" @click="emit('change', undefined)">Leave as is</button>
        <button v-else-if="s.in_console" type="button" class="link" style="font-size: 12px" title="Stop setting it here, so the command line decides" @click="emit('change', 'reset')">Back to the command line</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.setting { display: flex; flex-wrap: wrap; gap: 16px; padding: 10px 0; border-bottom: 1px solid var(--hair); }
.setting.edited { background: var(--tealbg); box-shadow: inset 3px 0 0 var(--teal); padding-left: 10px; }
.focus { outline: 1.5px solid var(--teal); }
</style>

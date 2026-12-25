<script setup lang="ts">
// A write rule: a path pattern and the checks a write there must pass.
import type { Check, WriteRule } from '../../lib/access-config'
import CheckRow from './CheckRow.vue'

const rule = defineModel<WriteRule>({ required: true })
const emit = defineEmits<{ remove: [] }>()

function add(list: 'checks' | 'pre_checks') {
  rule.value[list].push({ type: 'segment_equals_session', segment: 'userId' } as Check)
}
function drop(list: 'checks' | 'pre_checks', i: number) {
  rule.value[list].splice(i, 1)
}
</script>

<template>
  <div class="rule pp-sub">
    <div class="top">
      <label class="pp-field grow">
        <span>Writes to</span>
        <input v-model="rule.path" class="pb-input" placeholder="/chat/room/{roomId}/messages" spellcheck="false" />
      </label>
      <label class="pp-field">
        <span>Pass when</span>
        <select v-model="rule.mode" class="pb-select">
          <option value="all">every check passes</option>
          <option value="any">any check passes</option>
        </select>
      </label>
      <button type="button" class="pb-btn small danger" @click="emit('remove')">Remove rule</button>
    </div>
    <label class="pp-check"><input v-model="rule.allow_null_write" type="checkbox" /> Deleting (writing null) skips the checks below</label>

    <h3>Checks</h3>
    <CheckRow v-for="(c, i) in rule.checks" :key="i" v-model="rule.checks[i]" @remove="drop('checks', i)" />
    <p v-if="!rule.checks.length" class="pp-empty">No checks: anyone whose scopes allow it may write here (a sign-in that names no user is refused). Add one to hold writes.</p>
    <button type="button" class="pb-btn small" @click="add('checks')">Add a check</button>

    <template v-if="rule.allow_null_write || rule.pre_checks.length">
      <h3>Checks that run on deletes too</h3>
      <CheckRow v-for="(c, i) in rule.pre_checks" :key="i" v-model="rule.pre_checks[i]" @remove="drop('pre_checks', i)" />
      <button type="button" class="pb-btn small" @click="add('pre_checks')">Add one</button>
    </template>
  </div>
</template>

<style scoped>
.top { display: flex; flex-wrap: wrap; align-items: end; gap: var(--sp3); margin-bottom: var(--sp2); }
.grow { flex: 1; min-width: 240px; }
h3 { margin-top: var(--sp3) !important; }
.pb-btn.small { margin-top: var(--sp2); }
</style>

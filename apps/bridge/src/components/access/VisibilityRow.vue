<script setup lang="ts">
// Who sees a part of the Studio's state when they join or ask for it.
import { computed } from 'vue'
import type { VisibilityRule, Visible } from '../../lib/access-config'

const rule = defineModel<VisibilityRule>({ required: true })
const emit = defineEmits<{ remove: [] }>()

const match = computed(() => (rule.value.path !== undefined ? 'path' : rule.value.path_contains !== undefined ? 'contains' : 'all'))

function setMatch(m: string) {
  const next = { ...rule.value }
  const text = next.path ?? next.path_contains ?? ''
  delete next.path
  delete next.path_contains
  if (m === 'path') next.path = text
  if (m === 'contains') next.path_contains = text
  rule.value = next
}

function setPattern(v: string) {
  rule.value = { ...rule.value, [match.value === 'contains' ? 'path_contains' : 'path']: v }
}

function setVisible(v: string) {
  const val: Visible = v === 'true' ? true : v === 'false' ? false : (v as Visible)
  rule.value = { ...rule.value, visible: val }
}

function setText(k: 'owner_segment' | 'public_sub' | 'lookup' | 'unless_set', v: string) {
  const next = { ...rule.value }
  if (v) next[k] = v
  else delete next[k]
  rule.value = next
}
</script>

<template>
  <div class="vis pp-sub">
    <div class="pp-grid">
      <label class="pp-field">
        <span>Matches</span>
        <select class="pb-select" :value="match" @change="setMatch(($event.target as HTMLSelectElement).value)">
          <option value="path">addresses like</option>
          <option value="contains">addresses containing</option>
          <option value="all">everything</option>
        </select>
      </label>
      <label v-if="match !== 'all'" class="pp-field">
        <span>{{ match === 'path' ? 'Pattern' : 'Text' }}</span>
        <input class="pb-input" :value="rule.path ?? rule.path_contains ?? ''" spellcheck="false" placeholder="/chat/user/{userId}/**" @input="setPattern(($event.target as HTMLInputElement).value)" />
      </label>
      <label class="pp-field">
        <span>Seen by</span>
        <select class="pb-select" :value="String(rule.visible)" @change="setVisible(($event.target as HTMLSelectElement).value)">
          <option value="true">everyone</option>
          <option value="false">no one</option>
          <option value="owner">only its owner</option>
          <option value="require_state_not_null">only when something is set</option>
        </select>
      </label>
      <label v-if="rule.visible === 'owner'" class="pp-field">
        <span>Owner is the path part</span>
        <input class="pb-input" :value="rule.owner_segment ?? ''" placeholder="userId" spellcheck="false" @input="setText('owner_segment', ($event.target as HTMLInputElement).value)" />
      </label>
      <label v-if="rule.visible === 'owner'" class="pp-field">
        <span>Everyone sees the sub-path</span>
        <input class="pb-input" :value="rule.public_sub ?? ''" placeholder="profile" spellcheck="false" @input="setText('public_sub', ($event.target as HTMLInputElement).value)" />
      </label>
      <label v-if="rule.visible === 'require_state_not_null'" class="pp-field">
        <span>Set at</span>
        <input class="pb-input" :value="rule.lookup ?? ''" placeholder="/chat/room/{roomId}/members/{session}" spellcheck="false" @input="setText('lookup', ($event.target as HTMLInputElement).value)" />
      </label>
      <label v-if="match === 'path'" class="pp-field">
        <span>Hidden while set at</span>
        <input class="pb-input" :value="rule.unless_set ?? ''" placeholder="optional, such as a ban" spellcheck="false" @input="setText('unless_set', ($event.target as HTMLInputElement).value)" />
      </label>
    </div>
    <button type="button" class="pb-btn small quiet" @click="emit('remove')">Remove</button>
  </div>
</template>

<style scoped>
.vis { display: flex; align-items: flex-end; gap: var(--sp3); }
.vis .pp-grid { flex: 1; }
</style>

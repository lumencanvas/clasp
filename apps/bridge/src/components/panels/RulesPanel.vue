<script setup lang="ts">
// Rules: when this, do that, run by the Studio. Saved as the relay's rules
// file for any relay, and opened from one.
import { computed, ref } from 'vue'
import type { Rule } from '../../lib/types'
import { ruleWords } from '../../lib/rule-words'
import { useRules } from '../../composables/useRules'
import { useStudio } from '../../composables/useStudio'
import { useNotifications } from '../../composables/useNotifications'
import RuleSheet from '../rules/RuleSheet.vue'

const { rules: list, add, update, remove, toggle, duplicate, exportRulesFile, openRulesFile, enabledCount } = useRules()
const { studio, reconfigure } = useStudio()
const { notify } = useNotifications()

// The list is read-only outside useRules; the page reads it as rules.
const rules = computed(() => list.value as unknown as Rule[])
const editing = ref<Rule | null | undefined>(undefined)
const running = computed(() => !!studio.value?.useRules && !studio.value?.isRemote)
const busy = ref(false)

function save(rule: Rule) {
  if (rules.value.some((r) => r.id === rule.id)) update(rule.id, rule)
  else add(rule)
  editing.value = undefined
}

async function run(on: boolean) {
  busy.value = true
  const ok = await reconfigure({ useRules: on })
  busy.value = false
  if (ok) notify(on ? 'The Studio runs these rules' : 'The Studio no longer runs rules', 'success')
}

async function apply() {
  busy.value = true
  const ok = await reconfigure({})
  busy.value = false
  if (ok) notify('The Studio restarted with these rules', 'success')
}
</script>

<template>
  <div class="pp">
    <header class="pp-head">
      <div>
        <h1>Rules</h1>
        <p>
          When something happens on the Studio, if it should, do something: turn a fan on when a sensor
          reads hot, mirror one value to another, fire a cue every minute. The Studio runs them, with no app open.
        </p>
      </div>
      <div class="actions">
        <button class="pb-btn" @click="openRulesFile">Open a rules file</button>
        <button class="pb-btn" :disabled="!enabledCount" @click="exportRulesFile()">Save as a file</button>
        <button class="pb-btn primary" @click="editing = null">Add a rule</button>
      </div>
    </header>

    <div v-if="studio?.isRemote" class="pp-note">
      <span>The Studio is a joined one: its rules are set where it runs. Save these as a file for it.</span>
    </div>
    <div v-else-if="running" class="pp-note">
      <span>The Studio runs the {{ enabledCount }} rule{{ enabledCount === 1 ? '' : 's' }} switched on. Changes take effect when it restarts.</span>
      <button class="pb-btn small" :disabled="busy" @click="apply">Restart it with them</button>
      <button class="pb-btn small quiet" :disabled="busy" @click="run(false)">Stop running them</button>
    </div>
    <div v-else class="pp-note warn">
      <span>The Studio does not run these. {{ enabledCount ? '' : 'Add one first.' }}</span>
      <button class="pb-btn small primary" :disabled="busy || !enabledCount" @click="run(true)">Run them on the Studio</button>
    </div>

    <section class="pp-panel">
      <p v-if="!rules.length" class="pp-empty">No rules yet. Add one, or open a rules file written for a relay.</p>
      <div v-for="rule in rules" :key="rule.id" class="rule pp-row" :class="{ off: !rule.enabled }">
        <button
          type="button"
          class="pb-switch"
          role="switch"
          :aria-checked="rule.enabled"
          :aria-label="`${rule.name} on`"
          @click="toggle(rule.id)"
        />
        <div class="what">
          <b>{{ rule.name }}</b>
          <span>{{ ruleWords(rule) }}</span>
        </div>
        <button class="pb-btn small" @click="editing = rule">Change</button>
        <button class="pb-btn small quiet" @click="duplicate(rule.id)">Copy</button>
        <button class="pb-btn small quiet" @click="remove(rule.id)">Remove</button>
      </div>
    </section>

    <RuleSheet v-if="editing !== undefined" :rule="editing" @save="save" @close="editing = undefined" />
  </div>
</template>

<style scoped>
.rule { gap: var(--sp3); padding: var(--sp3) 0; }
.what { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.what b { font: 700 14px/1.3 var(--font-body); color: var(--ink); }
.what span { font: 500 13px/1.4 var(--font-code); color: var(--graphite); overflow-wrap: anywhere; }
.off .what { opacity: .55; }
</style>

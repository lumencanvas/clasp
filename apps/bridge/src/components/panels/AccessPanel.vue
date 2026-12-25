<script setup lang="ts">
// Access: who may read and write what, as the relay's app config. The
// Studio runs it when told to; it also saves as a file for any relay.
import { computed, ref } from 'vue'
import { accessProblems, newId } from '../../lib/access-config'
import { studioCode } from '../../lib/studio-code'
import { useAppConfig } from '../../composables/useAppConfig'
import { useStudio } from '../../composables/useStudio'
import { useNotifications } from '../../composables/useNotifications'
import WriteRuleCard from '../access/WriteRuleCard.vue'
import VisibilityRow from '../access/VisibilityRow.vue'

const { access, leftOut, saveFile, openFile, hasRules } = useAppConfig()
const { studio, reconfigure } = useStudio()
const { notify } = useNotifications()

const running = computed(() => !!studio.value?.useAppConfig && !studio.value?.isRemote)
// What the relay would refuse: the Studio is not restarted on these.
const problems = computed(() => accessProblems(access.value))
const busy = ref(false)

async function run(on: boolean) {
  busy.value = true
  // Sign-in needs the Studio to ask for a code (its own devices use it).
  const needsCode = on && !studio.value?.token
  const ok = await reconfigure(needsCode ? { useAppConfig: on, authEnabled: true, token: studioCode() } : { useAppConfig: on })
  busy.value = false
  if (ok) {
    notify(
      on ? (needsCode ? 'The Studio runs these access settings, and now asks for a code: see it under the Studio' : 'The Studio runs these access settings') : 'The Studio no longer runs access settings',
      'success'
    )
  }
}

async function apply() {
  busy.value = true
  const ok = await reconfigure({})
  busy.value = false
  if (ok) notify('The Studio restarted with these settings', 'success')
}

const newScope = ref('')
const EXAMPLES = ['read:/**', 'write:/chat/user/{userId}/**', 'write:/game/room/*/player/{userId}']
function addScope(s = newScope.value) {
  const t = s.trim()
  if (!t || access.value.scopes.includes(t)) return
  access.value.scopes.push(t)
  newScope.value = ''
}

function addRule() {
  access.value.write_rules.push({ id: newId(), path: '', mode: 'all', allow_null_write: false, pre_checks: [], checks: [] })
}
function addVisibility() {
  access.value.snapshot_visibility.push({ id: newId(), path: '', visible: 'owner', owner_segment: 'userId' })
}
function addRedaction() {
  access.value.snapshot_transforms.push({ id: newId(), path: '', redact_fields: [] })
}
</script>

<template>
  <div class="pp">
    <header class="pp-head">
      <div>
        <h1>Access</h1>
        <p>
          Who may read and write what on the Studio, for apps people sign in to. These are the relay's
          app config: save them as a file for any relay, or open one written for a relay.
        </p>
      </div>
      <div class="actions">
        <button class="pb-btn" @click="openFile">Open an app config</button>
        <button class="pb-btn" @click="saveFile">Save as a file</button>
      </div>
    </header>

    <div v-if="leftOut" class="pp-note warn">
      <span>
        {{ leftOut }} check{{ leftOut === 1 ? '' : 's' }} from this Bridge before 5.1 had no match in the relay and
        {{ leftOut === 1 ? 'was' : 'were' }} left out. Look over the write rules below.
      </span>
      <button class="pb-btn small quiet" @click="leftOut = 0">Done</button>
    </div>
    <div v-if="problems.length" class="pp-note warn problems">
      <span>The relay would refuse these settings. Fix them before the Studio runs them:</span>
      <ul><li v-for="p in problems" :key="p">{{ p }}</li></ul>
    </div>
    <div v-if="studio?.isRemote" class="pp-note">
      <span>The Studio is a joined one: its access settings are set where it runs. Save these as a file for it.</span>
    </div>
    <div v-else-if="running" class="pp-note">
      <span>The Studio runs these. Changes take effect when it restarts.</span>
      <button class="pb-btn small" :disabled="busy || problems.length > 0" @click="apply">Restart it with them</button>
      <button class="pb-btn small quiet" :disabled="busy" @click="run(false)">Stop using them</button>
    </div>
    <div v-else class="pp-note warn">
      <span>The Studio does not run these. {{ hasRules() ? '' : 'Add some first.' }}</span>
      <button class="pb-btn small primary" :disabled="busy || !hasRules() || problems.length > 0" @click="run(true)">Run them on the Studio</button>
    </div>

    <section class="pp-panel">
      <header><h2>What signed-in apps may do</h2><small>scopes</small></header>
      <p>
        Each app that signs in gets these. <code>{userId}</code> becomes the signed-in user, so
        <code>write:/chat/user/{userId}/**</code> lets each person write only their own part.
        The Studio's code always has full access.
      </p>
      <div v-if="access.scopes.length" class="pp-chips">
        <span v-for="(s, i) in access.scopes" :key="s" class="pp-chip">
          {{ s }}
          <button class="x" :aria-label="`Remove ${s}`" title="Remove" @click="access.scopes.splice(i, 1)">&times;</button>
        </span>
      </div>
      <form class="add" @submit.prevent="addScope()">
        <input v-model="newScope" class="pb-input" placeholder="read:/** or write:/app/{userId}/**" spellcheck="false" aria-label="New scope" />
        <button class="pb-btn">Add</button>
      </form>
      <div class="examples">
        <span>Common:</span>
        <button v-for="e in EXAMPLES" :key="e" class="pb-btn small quiet" @click="addScope(e)">{{ e }}</button>
      </div>
    </section>

    <section class="pp-panel">
      <header><h2>Checks on writes</h2><small>write rules, first match wins</small></header>
      <p>
        A write to an address that matches a rule is let in only when its checks pass. Name parts of
        the path in braces, such as <code>/chat/room/{roomId}/meta</code>, and use them in the checks.
      </p>
      <WriteRuleCard
        v-for="(r, i) in access.write_rules"
        :key="r.id"
        v-model="access.write_rules[i]"
        @remove="access.write_rules.splice(i, 1)"
      />
      <p v-if="!access.write_rules.length" class="pp-empty">No checks: writes are held only by the scopes above.</p>
      <button class="pb-btn add-btn" @click="addRule">Add a write rule</button>
    </section>

    <section class="pp-panel">
      <header><h2>What apps see when they join</h2><small>visibility, first match wins</small></header>
      <p>Parts of the state can be hidden from everyone, or shown only to their owner.</p>
      <VisibilityRow
        v-for="(v, i) in access.snapshot_visibility"
        :key="v.id"
        v-model="access.snapshot_visibility[i]"
        @remove="access.snapshot_visibility.splice(i, 1)"
      />
      <p v-if="!access.snapshot_visibility.length" class="pp-empty">Everything is seen by everyone who may read it.</p>
      <button class="pb-btn add-btn" @click="addVisibility">Add a visibility rule</button>
    </section>

    <section class="pp-panel">
      <header><h2>Hidden fields</h2><small>redaction</small></header>
      <p>Fields taken out of values before others see them, such as an email in a profile.</p>
      <div v-for="(t, i) in access.snapshot_transforms" :key="t.id" class="pp-row">
        <input v-model="t.path" class="pb-input" placeholder="/chat/user/*/profile" spellcheck="false" aria-label="Addresses" />
        <input
          class="pb-input"
          :value="t.redact_fields.join(', ')"
          placeholder="email, phone"
          aria-label="Fields to hide"
          @input="t.redact_fields = ($event.target as HTMLInputElement).value.split(',').map((f) => f.trim()).filter(Boolean)"
        />
        <button class="pb-btn small quiet" @click="access.snapshot_transforms.splice(i, 1)">Remove</button>
      </div>
      <p v-if="!access.snapshot_transforms.length" class="pp-empty">No fields are hidden.</p>
      <button class="pb-btn add-btn" @click="addRedaction">Hide fields</button>
    </section>

    <section class="pp-panel">
      <header><h2>Sign-in limits</h2><small>per address, against guessing</small></header>
      <div class="pp-grid">
        <label class="pp-field"><span>Sign-in tries</span><input v-model.number="access.rate_limits.login_max_attempts" class="pb-input" type="number" min="1" /></label>
        <label class="pp-field"><span>...within seconds</span><input v-model.number="access.rate_limits.login_window_secs" class="pb-input" type="number" min="1" /></label>
        <label class="pp-field"><span>Sign-ups</span><input v-model.number="access.rate_limits.register_max_attempts" class="pb-input" type="number" min="1" /></label>
        <label class="pp-field"><span>...within seconds</span><input v-model.number="access.rate_limits.register_window_secs" class="pb-input" type="number" min="1" /></label>
      </div>
    </section>
  </div>
</template>

<style scoped>
code { font: 500 12px/1 var(--font-code); background: var(--paper); padding: 2px 5px; border-radius: 4px; }
.x { width: 22px; height: 22px; border: 0; border-radius: 50%; background: transparent; color: var(--graphite); font: 600 16px/1 var(--font-body); cursor: pointer; }
.x:hover { background: var(--ember-wash); color: var(--ember); }
.x:focus-visible { outline: 2px solid var(--verdigris); }
.add { display: flex; gap: var(--sp2); }
.problems { flex-direction: column; align-items: flex-start; }
.problems ul { margin: var(--sp1) 0 0; padding-left: var(--sp5); font: 500 13px/1.5 var(--font-body); }
.examples { display: flex; flex-wrap: wrap; align-items: center; gap: var(--sp1); margin-top: var(--sp2); font: 600 12px/1 var(--font-body); color: var(--pencil); }
.examples .pb-btn { font-family: var(--font-code); }
.add-btn { margin-top: var(--sp3); }
.pp-row .pb-input:first-child { flex: 1.2; }
.pp-row .pb-input { flex: 1; }
</style>

<script setup lang="ts">
// The application's own rules, from the app config the relay started with
// (--app-config): the scopes each user's token gets, who may write where,
// and what each client sees. Try a write as a user against the state held
// now, without writing. An admin can give the relay a new file, which it
// reads at its next start.
import { computed, ref } from 'vue'
import Icon from '../components/Icon.vue'
import { api } from '../lib/api'
import { checkWords, expand, visibilityWhere, visibilityWords, type AppBody, type Tried } from '../lib/appRules'
import { usePoll } from '../lib/poll'
import { allows, myNamespaces } from '../lib/session'

const { data, error, reload } = usePoll(() => api.get<AppBody>('/app'), 15000)
const cfg = computed(() => data.value?.in_force ?? null)
const where = myNamespaces()[0]

// Try a write.
const user = ref('')
const address = ref('')
const valueText = ref('')
const tried = ref<Tried | null>(null)
const triedAs = ref('')
const tryError = ref('')

async function tryIt() {
  tryError.value = ''
  tried.value = null
  let value: unknown = null
  if (valueText.value.trim()) {
    try {
      value = JSON.parse(valueText.value)
    } catch {
      tryError.value = 'The value is not JSON: write 1, "text", true, null or {"owner": "ann"}.'
      return
    }
  }
  try {
    tried.value = await api.post<Tried>('/app/try', { user: user.value, address: address.value.trim(), value })
    triedAs.value = user.value.trim()
  } catch (e) {
    tryError.value = (e as Error).message
  }
}

/** The address's parts as the matched rule names them. */
const capturesText = computed(() =>
  Object.entries(tried.value?.captures ?? {}).map(([k, v]) => '{' + k + '} = ' + v).join(', '),
)

/** The checks of the deciding rule that refused, in words. */
const refusing = computed(() => {
  const t = tried.value
  const rule = t && t.rule !== null ? cfg.value?.write_rules[t.rule] : undefined
  if (!t || !rule) return []
  const pairs = [
    ...rule.pre_checks.map((c, j) => ({ c, v: t.pre_checks[j], always: true })),
    ...rule.checks.map((c, j) => ({ c, v: t.checks[j], always: false })),
  ]
  return pairs
    .filter((p) => p.v && !p.v.passed)
    .map((p) => ({ words: (p.always ? 'Always: ' : '') + checkWords(p.c), detail: p.v!.detail }))
})

/** Whether the token and the write rules both let it through. */
const allowed = computed(() => !!tried.value && tried.value.passed && (tried.value.scopes === null || !!tried.value.scope))
const verdictOf = (rule: number, pre: boolean, index: number) => {
  const t = tried.value
  if (!t || t.rule !== rule) return null
  return (pre ? t.pre_checks : t.checks)[index] ?? null
}

// A new app config, for the next start.
const editing = ref(false)
const text = ref('')
const checked = ref<{ ok: boolean; problem: string | null; warnings: string[] } | null>(null)
const note = ref('')
const failed = ref('')

function edit() {
  text.value = JSON.stringify(cfg.value ?? { scopes: [], write_rules: [] }, null, 2)
  checked.value = null
  note.value = ''
  editing.value = true
}

async function pick(e: Event) {
  const file = (e.target as HTMLInputElement).files?.[0]
  if (!file) return
  text.value = await file.text()
  checked.value = null
}

async function check() {
  failed.value = ''
  try {
    checked.value = await api.post('/app/check', { text: text.value })
  } catch (e) {
    failed.value = (e as Error).message
  }
}

async function save() {
  failed.value = ''
  try {
    await api.post('/app', { text: text.value })
    editing.value = false
    checked.value = null
    note.value = 'Saved to the file.'
    await reload()
  } catch (e) {
    failed.value = (e as Error).message
  }
}

function download() {
  const blob = new Blob([JSON.stringify(cfg.value, null, 2) + '\n'], { type: 'application/json' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = 'app-config.json'
  a.click()
  URL.revokeObjectURL(a.href)
}
</script>

<template>
  <div class="page">
    <div class="page-head">
      <div class="intro">
        <h1 class="h" style="font-size: 34px">App rules</h1>
        <span>What the application allows: the scopes each user's token gets, who may write where, and what each client sees.</span>
      </div>
      <div v-if="cfg" class="row" style="gap: 8px">
        <button class="btn" @click="download">Download</button>
        <button v-if="allows('configure') && data?.file" class="btn" @click="edit">Replace</button>
      </div>
    </div>

    <p v-if="error" class="error">{{ error }}</p>

    <div v-if="data && (!data.available || !cfg)" class="banner warn">
      <Icon name="alert" />
      <div class="stack" style="gap: 4px">
        <b>This relay has no app config.</b>
        <span>Start it with <code>--app-config app.json</code> to give each user's token scopes, check writes against the state already held, and hide or trim what clients see.</span>
        <RouterLink to="/settings?flag=--app-config">See the setting</RouterLink>
      </div>
    </div>

    <template v-if="data && cfg">
      <p class="dim m" style="margin: 0; font-size: 12px">{{ data.file ? `Read from ${data.file} when the relay started` : 'Given to the relay when it started' }}</p>
      <div v-if="data.file_problem" class="banner bad" role="alert">
        <Icon name="alert" />
        <span>The file as it is now could not be used, so the relay would not start on it: {{ data.file_problem }}</span>
      </div>
      <div v-else-if="data.file_changed" class="banner warn">
        <Icon name="alert" />
        <span>The file holds something other than what is in force. The relay uses it from its next start; this page shows what is in force now. <RouterLink to="/settings">Restart from Settings</RouterLink></span>
      </div>
      <div v-for="w in data.warnings" :key="w" class="banner warn"><Icon name="alert" /><span>{{ w }}</span></div>
      <p v-if="note" class="banner ok" role="status">{{ note }}</p>
      <p v-if="failed" class="banner bad" role="alert">{{ failed }}</p>

      <form v-if="editing" class="card stack" style="gap: 10px" @submit.prevent="save">
        <span class="lbl">A new app config</span>
        <span class="dim" style="font-size: 13px">Edit it here or load a file. Check it, then save: the relay reads it at its next start, and a file it could not use is not saved.</span>
        <textarea v-model="text" class="in m" rows="18" spellcheck="false" aria-label="App config as JSON" style="font-size: 12px" @input="checked = null" />
        <div class="row" style="gap: 8px">
          <label class="btn sm" style="cursor: pointer">Load a file<input type="file" accept=".json,application/json" class="sr" @change="pick" /></label>
          <button class="btn sm" type="button" @click="check">Check</button>
          <button class="btn p sm" type="submit" :disabled="!checked?.ok">Save for the next start</button>
          <button class="btn sm" type="button" @click="editing = false">Cancel</button>
        </div>
        <p v-if="checked && !checked.ok" class="error" role="alert" style="margin: 0">{{ checked.problem }}</p>
        <p v-else-if="checked" class="dim" style="margin: 0" role="status">The relay can use it.<template v-if="checked.warnings.length"> Worth fixing: {{ checked.warnings.join(' ') }}</template></p>
      </form>

      <form class="card stack" style="gap: 10px" @submit.prevent="tryIt">
        <span class="lbl">Try a write</span>
        <span class="dim" style="font-size: 13px">As a user, against the values held now. Nothing is written.</span>
        <div class="row" style="gap: 8px; align-items: flex-end">
          <label class="field" style="flex: 1 1 140px">
            <span class="lbl">User id</span>
            <input v-model="user" class="in m" placeholder="alice" spellcheck="false" autocomplete="off" />
          </label>
          <label class="field" style="flex: 3 1 260px">
            <span class="lbl">Address</span>
            <input v-model="address" class="in m" :placeholder="where ? `${where}/...` : '/app/room/lobby/meta'" spellcheck="false" autocomplete="off" required />
          </label>
          <label class="field" style="flex: 2 1 200px">
            <span class="lbl">Value, as JSON</span>
            <input v-model="valueText" class="in m" placeholder='{"creatorId": "alice"}' spellcheck="false" autocomplete="off" />
          </label>
          <button class="btn p" type="submit">Try</button>
        </div>
        <p v-if="tryError" class="error" role="alert" style="margin: 0">{{ tryError }}</p>
        <div v-if="tried" class="stack" style="gap: 8px" role="status">
          <div class="row" style="gap: 8px">
            <span :class="['pill', allowed ? 'ok' : 'bad']">{{ allowed ? 'Allowed' : 'Refused' }}</span>
            <span v-if="tried.scopes && !tried.scope">No scope of {{ triedAs }}'s lets them set this, so the relay refuses it before the write rules.</span>
            <span v-else-if="!tried.passed">The write rules refuse it. The writer is told: <span class="m">{{ tried.told }}</span></span>
            <span v-else-if="tried.rule === null">No write rule covers this address{{ tried.scopes ? `, and ${tried.scope} lets ${triedAs} set it` : '' }}.</span>
            <span v-else>Write rule {{ tried.rule + 1 }} lets it through{{ tried.scopes ? `, and ${tried.scope} lets ${triedAs} set it` : '' }}.</span>
          </div>
          <span v-if="tried.scopes === null && triedAs" class="dim" style="font-size: 13px">The app config gives no scopes, so whether a token may write here depends on the token itself.</span>
          <span v-if="!triedAs" class="dim" style="font-size: 13px">No user id: tried as a token that names nobody.</span>
          <span v-if="tried.skipped" class="dim" style="font-size: 13px">{{ tried.skipped }}</span>
          <div v-if="tried.rule !== null && cfg.write_rules[tried.rule]" class="stack" style="gap: 4px">
            <span>Decided by <a :href="`#rule-${tried.rule + 1}`">rule {{ tried.rule + 1 }}</a>, <span class="m">{{ cfg.write_rules[tried.rule]!.path }}</span><span v-if="capturesText" class="dim m" style="font-size: 12px"> ({{ capturesText }})</span></span>
            <ul class="checks">
              <li v-for="(v, j) in refusing" :key="j">
                <span class="pill bad">refuses</span>
                <span>{{ v.words }}</span>
                <span v-if="v.detail" class="dim m" style="font-size: 12px">{{ v.detail }}</span>
              </li>
            </ul>
          </div>
        </div>
      </form>

      <section class="card stack" style="gap: 8px">
        <span class="lbl">Scopes each user's token gets</span>
        <span class="dim" style="font-size: 13px">When a user signs in, registers or takes a guest token, <code>{userId}</code> becomes their id.</span>
        <p v-if="!cfg.scopes.length" class="dim" style="margin: 0">None: a token from the sign-in endpoints grants nothing.</p>
        <ul v-else class="m scopes">
          <li v-for="s in cfg.scopes" :key="s" :class="{ hit: tried?.scope && tried.scope === expand(s, triedAs) }">{{ triedAs ? expand(s, triedAs) : s }}</li>
        </ul>
      </section>

      <section class="card stack" style="gap: 10px">
        <span class="lbl">Who may write where</span>
        <span class="dim" style="font-size: 13px">The first rule whose path matches decides; an address no rule covers is left to the token's scopes. <code>{session}</code> is the writer's id.</span>
        <p v-if="!cfg.write_rules.length" class="dim" style="margin: 0">No write rules.</p>
        <div v-for="(r, i) in cfg.write_rules" :id="`rule-${i + 1}`" :key="i" :class="['rule', { hit: tried?.rule === i }]">
          <div class="row" style="gap: 8px">
            <span class="lbl">{{ i + 1 }}</span>
            <span class="m" style="font-weight: 700">{{ r.path }}</span>
            <span class="dim" style="font-size: 13px">{{ r.checks.length > 1 ? (r.mode === 'any' ? 'one check is enough' : 'every check must pass') : '' }}{{ r.allow_null_write ? (r.checks.length > 1 ? '; ' : '') + 'a null value skips the checks' : '' }}</span>
          </div>
          <ul class="checks">
            <li v-for="(c, j) in r.pre_checks" :key="`p${j}`">
              <span v-if="verdictOf(i, true, j)" :class="['pill', verdictOf(i, true, j)!.passed ? 'ok' : 'bad']">{{ verdictOf(i, true, j)!.passed ? 'passes' : 'refuses' }}</span>
              <span>Always: {{ checkWords(c) }}</span>
              <span v-if="verdictOf(i, true, j)?.detail" class="dim m" style="font-size: 12px">{{ verdictOf(i, true, j)!.detail }}</span>
            </li>
            <li v-for="(c, j) in r.checks" :key="`c${j}`">
              <span v-if="verdictOf(i, false, j)" :class="['pill', verdictOf(i, false, j)!.passed ? 'ok' : 'bad']">{{ verdictOf(i, false, j)!.passed ? 'passes' : 'refuses' }}</span>
              <span>{{ checkWords(c) }}</span>
              <span v-if="verdictOf(i, false, j)?.detail" class="dim m" style="font-size: 12px">{{ verdictOf(i, false, j)!.detail }}</span>
            </li>
            <li v-if="!r.pre_checks.length && !r.checks.length" class="dim">No checks: anyone whose token may write here may.</li>
          </ul>
        </div>
      </section>

      <section class="card stack" style="gap: 8px">
        <span class="lbl">What each client sees</span>
        <span class="dim" style="font-size: 13px">In snapshots, replies and live updates alike. The first visibility rule that matches decides; an address none covers is seen by everyone. The values held are not changed.</span>
        <div v-if="cfg.snapshot_visibility.length" class="scroll">
          <table class="t">
            <thead><tr><th scope="col">Where</th><th scope="col">Who sees it</th></tr></thead>
            <tbody>
              <tr v-for="(v, i) in cfg.snapshot_visibility" :key="i"><td class="m">{{ visibilityWhere(v) }}</td><td>{{ visibilityWords(v) }}</td></tr>
            </tbody>
          </table>
        </div>
        <p v-else class="dim" style="margin: 0">No visibility rules: every client sees every value its token may read.</p>
        <div v-if="cfg.snapshot_transforms.length" class="scroll">
          <table class="t">
            <thead><tr><th scope="col">Where</th><th scope="col">Fields taken out before a client receives it</th></tr></thead>
            <tbody>
              <tr v-for="(t, i) in cfg.snapshot_transforms" :key="i"><td class="m">{{ t.path }}</td><td class="m">{{ t.redact_fields.join(', ') }}</td></tr>
            </tbody>
          </table>
        </div>
      </section>

      <section v-if="cfg.rate_limits" class="card stack" style="gap: 6px">
        <span class="lbl">Sign-in limits</span>
        <span>{{ cfg.rate_limits.login_max_attempts }} sign-ins every {{ cfg.rate_limits.login_window_secs }} s, and {{ cfg.rate_limits.register_max_attempts }} registrations every {{ cfg.rate_limits.register_window_secs }} s, from one address.</span>
      </section>
    </template>
  </div>
</template>

<style scoped>
.scopes { margin: 0; padding-left: 18px; font-size: 13px; columns: 2 320px; column-gap: 32px; }
.rule { scroll-margin-top: 16px; border-top: 1.5px solid var(--hair); padding-top: 10px; display: flex; flex-direction: column; gap: 6px; }
.rule.hit { border-top-color: var(--teal); box-shadow: inset 3px 0 0 var(--teal); padding-left: 10px; }
.checks { margin: 0; padding-left: 18px; display: flex; flex-direction: column; gap: 4px; font-size: 14px; }
.checks li { display: flex; flex-wrap: wrap; gap: 6px; align-items: baseline; }
li.hit { color: var(--teal); font-weight: 700; }
</style>

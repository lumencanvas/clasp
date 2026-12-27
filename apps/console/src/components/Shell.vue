<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api } from '../lib/api'
import { groups, off, shown } from '../lib/nav'
import { app, refresh } from '../lib/session'
import ConfigChip from './ConfigChip.vue'
import Icon from './Icon.vue'
import Logo from './Logo.vue'
import Palette from './Palette.vue'

const route = useRoute()
const router = useRouter()

const visible = computed(() =>
  groups
    .map((g) => ({ ...g, pages: g.pages.filter(shown) }))
    .filter((g) => g.pages.length),
)

const me = computed(() => app.state?.me)
const open = computed(() => !app.host?.capabilities?.includes('auth') && app.host?.product === 'clasp-relay')

async function signOut() {
  await api.post('/logout').catch(() => undefined)
  await refresh()
  router.push('/login')
}
</script>

<template>
  <div class="shell">
    <nav aria-label="Console sections" class="side">
      <div class="brand">
        <Logo :size="34" />
        <div class="stack" style="gap: 0">
          <span class="h" style="font-size: 20px">CLASP</span>
          <span class="lbl" style="font-size: 10px">Console {{ app.state?.version }}</span>
        </div>
      </div>
      <div v-for="g in visible" :key="g.label" class="group">
        <span class="lbl" style="padding: 0 12px 4px; font-size: 10px">{{ g.label }}</span>
        <RouterLink
          v-for="it in g.pages"
          :key="it.to"
          :to="it.to"
          class="nav"
          :class="{ off: off(it) }"
          :aria-current="route.path === it.to ? 'page' : undefined"
        >
          <Icon :name="it.icon" />
          <span>{{ it.label }}</span>
          <span v-if="off(it)" class="lbl offtag">off</span>
        </RouterLink>
      </div>
      <div class="me">
        <div class="who">
          <span class="lbl" style="font-size: 10px">Signed in</span>
          <span style="font-weight: 700">{{ me?.name }}</span>
          <span class="m dim" style="font-size: 11px">{{ me?.role }}<template v-if="me?.namespaces?.length"> in {{ me.namespaces.join(', ') }}</template></span>
        </div>
        <div class="row" style="gap: 6px">
          <RouterLink to="/password" class="btn sm">Password</RouterLink>
          <button class="btn sm" @click="signOut">Sign out</button>
        </div>
        <a href="https://clasp.to/docs" class="m dim" style="font-size: 12px" rel="noreferrer" target="_blank">Docs and protocol spec</a>
      </div>
    </nav>
    <div class="body">
      <header class="top">
        <span class="pill teal" :title="app.host?.product"><span class="dot" />{{ app.state?.product || 'CLASP' }} {{ app.state?.version }}</span>
        <span v-if="open" class="pill warn" title="Anyone who can reach this relay may read and write everything">Open: no sign-in</span>
        <ConfigChip v-if="route.path !== '/settings'" />
        <Palette />
        <span class="spacer" />
        <div role="group" aria-label="Detail level" class="seg">
          <button class="btn" :aria-pressed="!app.advanced" @click="app.advanced = false">Simple</button>
          <button class="btn" :aria-pressed="app.advanced" @click="app.advanced = true">Advanced</button>
        </div>
        <button class="btn" aria-label="Switch between light and dark" @click="app.theme = app.theme === 'dark' ? 'light' : 'dark'">
          <Icon :name="app.theme === 'dark' ? 'sun' : 'moon'" />
          {{ app.theme === 'dark' ? 'Light' : 'Dark' }}
        </button>
      </header>
      <main><slot /></main>
    </div>
  </div>
</template>

<style scoped>
.shell { min-height: 100vh; display: flex; align-items: stretch; }
.side {
  flex: 0 0 232px; border-right: 1.5px solid var(--line); background: var(--card);
  display: flex; flex-direction: column; gap: 4px; padding: 16px 12px; position: sticky;
  top: 0; height: 100vh; overflow-y: auto;
}
.brand { display: flex; align-items: center; gap: 10px; padding: 4px 6px 14px; }
.group { display: flex; flex-direction: column; gap: 2px; padding-top: 10px; }
.nav {
  display: flex; align-items: center; gap: 10px; min-height: 40px; padding: 0 12px;
  font: 500 14px Archivo, sans-serif; text-decoration: none; color: var(--ink);
  border: 1.5px solid transparent;
}
.nav:hover { background: var(--warm); color: var(--ink); }
.nav[aria-current='page'] { background: var(--ink); color: var(--paper); box-shadow: 3px 3px 0 var(--teal); }
.nav.off { color: var(--dim); }
.offtag { margin-left: auto; font-size: 9px; }
.me { margin-top: auto; padding: 18px 6px 0; display: flex; flex-direction: column; gap: 8px; }
.who { border: 1.5px solid var(--line); padding: 10px; display: flex; flex-direction: column; gap: 2px; background: var(--paper); }
.body { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.top {
  display: flex; flex-wrap: wrap; align-items: center; gap: 10px; padding: 10px 28px;
  border-bottom: 1.5px solid var(--line); background: var(--card);
}
.spacer { flex: 1; }
.dot { width: 8px; height: 8px; background: var(--ok); display: inline-block; }
main { flex: 1; min-width: 0; }
@media (max-width: 760px) {
  .shell { flex-direction: column; }
  .side { position: static; height: auto; flex: none; border-right: 0; border-bottom: 1.5px solid var(--line); }
  .me { margin-top: 8px; }
}
</style>

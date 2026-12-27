<script setup lang="ts">
// What clients are told no: refusals by code over the window, the clients
// refused most, and the sign-ins refused lately (such a client never had a
// session, so this is the only place it shows).
import { computed } from 'vue'
import { meaning } from '../lib/codes'
import type { Refused } from '../lib/diagnostics'
import { count, duration, speaks } from '../lib/format'

const props = defineProps<{ refused: Refused; words: string }>()

const inWindow = computed(() => props.refused.codes.filter((c) => c.count > 0))
const before = computed(() => props.refused.codes.filter((c) => c.count === 0))
const ago = (ms: number) => (ms < 2000 ? 'just now' : `${duration(Math.round(ms / 1000))} ago`)
</script>

<template>
  <section class="card stack" style="gap: 12px">
    <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
      <span class="lbl">What clients are told no</span>
      <span class="dim" style="font-size: 12px">CLASP clients only: MQTT and OSC clients are answered in their own protocols, and their refusals are in the log.</span>
    </div>

    <p v-if="!refused.codes.length" class="dim" style="margin: 0">No client has been refused anything since the relay started.</p>
    <template v-else>
      <p v-if="!inWindow.length" class="dim" style="margin: 0">Nothing refused in {{ words }}.</p>
      <div v-if="inWindow.length || before.length" style="overflow-x: auto">
        <table class="t" style="min-width: 640px">
          <thead>
            <tr><th scope="col">Code</th><th scope="col">What it means</th><th scope="col" style="text-align: right">In {{ words }}</th><th scope="col" style="text-align: right">Since start</th><th scope="col">The newest said</th></tr>
          </thead>
          <tbody>
            <tr v-for="c in [...inWindow, ...before]" :key="c.code" :style="c.count ? '' : 'opacity: 0.6'">
              <td class="m">{{ c.code }}</td>
              <td>{{ meaning(c.code) }}</td>
              <td class="m" style="text-align: right">{{ count(c.count) }}</td>
              <td class="m" style="text-align: right">{{ count(c.total) }}</td>
              <td class="m dim" style="font-size: 12px">{{ c.last_message }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>

    <template v-if="refused.clients.length">
      <span class="lbl" style="margin-top: 6px">Connected clients refused most</span>
      <div style="overflow-x: auto">
        <table class="t" style="min-width: 640px">
          <thead><tr><th scope="col">Client</th><th scope="col" style="text-align: right">Refused</th><th scope="col">The last time</th></tr></thead>
          <tbody>
            <tr v-for="o in refused.clients" :key="o.id">
              <td>
                <RouterLink :to="`/clients?id=${encodeURIComponent(o.id)}`">{{ o.name || o.id.slice(0, 8) }}</RouterLink>
                <span v-if="o.subject" class="dim" style="font-size: 12px"> as {{ o.subject }}</span>
              </td>
              <td class="m" style="text-align: right">{{ count(o.refused) }}</td>
              <td v-if="o.last" class="m" style="font-size: 12px">
                {{ o.last.code }} {{ o.last.message }}<span v-if="o.last.address" class="dim"> at {{ o.last.address }}</span>
                <span class="dim">, {{ ago(o.last.ago_ms) }}</span>
              </td>
              <td v-else />
            </tr>
          </tbody>
        </table>
      </div>
    </template>

    <template v-if="refused.hellos.length">
      <span class="lbl" style="margin-top: 6px">Refused at sign-in, newest first</span>
      <div style="overflow-x: auto">
        <table class="t" style="min-width: 640px">
          <thead><tr><th scope="col">When</th><th scope="col">Called itself</th><th scope="col">From</th><th scope="col">Told</th></tr></thead>
          <tbody>
            <tr v-for="(h, i) in refused.hellos" :key="i">
              <td class="m" style="white-space: nowrap">{{ ago(h.ago_ms) }}</td>
              <td class="m">{{ h.name || '(no name)' }}</td>
              <td class="m">{{ h.from ?? '' }} <span class="dim" style="font-size: 12px">{{ h.transport ? speaks(h.transport) : '' }}</span></td>
              <td class="m" style="font-size: 12px; white-space: normal; overflow-wrap: anywhere">{{ h.code }} {{ h.message }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <span class="dim" style="font-size: 12px">The newest 50 are kept, in memory. A device refused here needs a token its key allows: see <RouterLink to="/access">Access</RouterLink>.</span>
    </template>
  </section>
</template>

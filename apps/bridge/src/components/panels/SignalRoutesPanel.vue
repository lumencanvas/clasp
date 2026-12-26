<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRoutes } from '../../composables/useRoutes'
import { isCable } from '../../lib/patch-model'
import type { SignalRoute } from '../../lib/types'
import SignalRouteCard from '../cards/SignalRouteCard.vue'
import SignalRouteModal from '../modals/SignalRouteModal.vue'

const { routes: all } = useRoutes()
// Cables live on the board; this page holds the routes drawn here.
const routes = computed(() => all.value.filter((r) => !isCable(r as SignalRoute)) as SignalRoute[])
const cables = computed(() => all.value.length - routes.value.length)
const modalRef = ref<InstanceType<typeof SignalRouteModal> | null>(null)

const hasRoutes = computed(() => routes.value.length > 0)

function openAdd() {
  modalRef.value?.open()
}

function openEdit(route: any) {
  modalRef.value?.open(route)
}
</script>

<template>
  <div class="pp">
    <header class="pp-head">
      <div>
        <h1>Routes</h1>
        <p>A route matches addresses by pattern and reshapes what passes, for what a single cable cannot say: every fader on a page, a whole topic tree, one address into another.</p>
      </div>
      <button class="pb-btn primary" @click="openAdd">New route</button>
    </header>
    <p v-if="cables" class="pp-note">
      {{ cables }} {{ cables === 1 ? 'cable runs' : 'cables run' }} on the patchbay, shaped there.
    </p>
    <section class="pp-panel">
      <template v-if="hasRoutes">
        <SignalRouteCard v-for="route in routes" :key="route.id" :route="route" @edit="openEdit" />
      </template>
      <p v-else class="pp-empty">No routes yet. Most setups only need cables; add a route when one address should feed many, or a pattern should land somewhere new.</p>
    </section>
    <SignalRouteModal ref="modalRef" />
  </div>
</template>

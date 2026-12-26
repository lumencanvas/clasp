<script setup lang="ts">
// Rename or remove a built in device: the test signals or the Studio side.
import { ref } from 'vue'
import { usePatch, TEST, type Device } from '../../composables/usePatch'
import { useNotifications } from '../../composables/useNotifications'
import type { Side } from '../../lib/patch-model'
import Sheet from './Sheet.vue'

const props = defineProps<{ device: Device; side: Side }>()
const emit = defineEmits<{ close: [] }>()

const { renameExtra, removeExtra } = usePatch()
const { notify } = useNotifications()
const name = ref(props.device.name)
const confirm = ref(false)

function save() {
  renameExtra(props.device.id, name.value.trim() || props.device.name)
  emit('close')
}

function remove() {
  if (!confirm.value) {
    confirm.value = true
    return
  }
  removeExtra(props.device.id, props.side)
  notify(`Removed ${props.device.name}`, 'success')
  emit('close')
}
</script>

<template>
  <Sheet
    :title="device.name"
    :subtitle="device.id === TEST ? 'Built in: a slow wave, a fast wave and a beat, made inside the Bridge.' : 'Addresses on the Studio, for apps that use a CLASP library.'"
    @close="emit('close')"
  >
    <form id="extra-form" @submit.prevent="save">
      <label class="pb-label" for="extra-name">Name</label>
      <input id="extra-name" v-model="name" class="pb-input prose" />
    </form>
    <template #footer>
      <button class="pb-btn danger" @click="remove">{{ confirm ? 'Remove it and its cables' : 'Remove' }}</button>
      <span style="flex: 1" />
      <button class="pb-btn" @click="emit('close')">Cancel</button>
      <button type="submit" form="extra-form" class="pb-btn primary">Save</button>
    </template>
  </Sheet>
</template>

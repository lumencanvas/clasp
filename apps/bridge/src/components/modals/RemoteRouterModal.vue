<script setup lang="ts">
import { ref } from 'vue'
import type { Router } from '../../lib/types'
import { useRouters } from '../../composables/useRouters'
import { useNotifications } from '../../composables/useNotifications'

const { add, edit } = useRouters()
const { notify } = useNotifications()

const dialogRef = ref<HTMLDialogElement | null>(null)
const router = ref<Router | null>(null)
const name = ref('')
const address = ref('')
const token = ref('')

function open(existing?: Router) {
  router.value = existing ?? null
  name.value = existing?.name ?? ''
  address.value = existing?.address ?? ''
  token.value = existing?.token ?? ''
  dialogRef.value?.showModal()
}

function close() {
  dialogRef.value?.close()
}

async function save() {
  const at = address.value.trim()
  if (router.value) edit(router.value.id)
  close()
  // add() says itself what went wrong, and keeps the router to try again
  const ok = await add({
    ...(router.value ?? {}),
    isRemote: true,
    error: undefined,
    name: name.value.trim() || `Remote Router @ ${at}`,
    address: at,
    remoteAddress: undefined,
    token: token.value.trim() || undefined,
  })
  if (ok) notify('Connected to the router', 'success')
}

defineExpose({ open, close })
</script>

<template>
  <dialog ref="dialogRef" class="modal" @click.self="close">
    <div class="modal-content">
      <div class="modal-header">
        <span class="modal-title">{{ router ? 'EDIT REMOTE ROUTER' : 'REMOTE ROUTER' }}</span>
        <button class="modal-close" @click="close">&times;</button>
      </div>
      <form @submit.prevent="save">
        <div class="form-group">
          <label class="form-label">Name</label>
          <input v-model="name" class="input" placeholder="Stage router" />
        </div>
        <div class="form-group">
          <label class="form-label">Address</label>
          <input v-model="address" class="input" required placeholder="192.168.1.10:7330 or wss://relay.example.org" />
        </div>
        <div class="form-group">
          <label class="form-label">Token</label>
          <input v-model="token" class="input" type="password" placeholder="Only if the router asks for one" />
        </div>
        <div class="modal-actions">
          <button type="button" class="btn btn-secondary" @click="close">CANCEL</button>
          <button type="submit" class="btn btn-primary">{{ router ? 'SAVE' : 'ADD' }}</button>
        </div>
      </form>
    </div>
  </dialog>
</template>

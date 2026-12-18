<script setup>
// Running several relays as one cluster over NATS (5.0). `config` is the
// configurator's reactive state; the fields write to it directly.
import ConfigSection from './ConfigSection.vue'
import FieldRow from './FieldRow.vue'
import ToggleSwitch from './ToggleSwitch.vue'

defineProps({
  config: { type: Object, required: true }
})
</script>

<template>
  <ConfigSection title="Cluster" :badge="config.clusterEnabled ? 'NATS' : ''">
    <FieldRow label="Enable Cluster" hint="relays as one over NATS">
      <ToggleSwitch v-model="config.clusterEnabled" />
    </FieldRow>
    <template v-if="config.clusterEnabled">
      <FieldRow label="NATS URL" v-model="config.natsUrl" placeholder="nats://n1:4222,nats://n2:4222" />
      <FieldRow label="Pod ID" v-model="config.podId" placeholder="relay-0" hint="default: generated" />
      <FieldRow label="State Backend">
        <select class="cs-select" v-model="config.stateBackend">
          <option value="memory">memory (each relay its own)</option>
          <option value="kv">kv (shared, JetStream KV)</option>
        </select>
      </FieldRow>
      <template v-if="config.stateBackend === 'kv'">
        <FieldRow label="KV Replicas" type="number" v-model="config.kvReplicas" hint="3 on a three-server NATS cluster" />
        <FieldRow label="Strict Params" v-model="config.strictParams" placeholder="/locks/**, /config/**" hint="revisions and locks hold across relays" />
      </template>
      <FieldRow label="Replay Patterns" v-model="config.replayPatterns" placeholder="/chat/**" hint="events logged for resumable subscriptions" />
      <FieldRow label="Welcome Snapshot">
        <select class="cs-select" v-model="config.welcomeSnapshot">
          <option value="">default (empty in a cluster)</option>
          <option value="full">full</option>
          <option value="empty">empty</option>
        </select>
      </FieldRow>
      <FieldRow label="Redis URL" v-model="config.redisUrl" placeholder="redis://redis:6379" hint="optional: which pod holds each session" />
    </template>
  </ConfigSection>
</template>

<style scoped>
.cs-select {
  padding: 0.4rem 0.6rem;
  font-family: 'JetBrains Mono', monospace;
  font-size: 0.82rem;
  background: var(--code-bg);
  color: var(--ink);
  border: 1px solid var(--border);
  border-radius: 3px;
  cursor: pointer;
}

.cs-select:focus {
  outline: none;
  border-color: var(--accent);
}
</style>

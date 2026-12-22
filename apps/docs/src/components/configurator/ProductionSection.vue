<script setup>
// Limits and security settings added in 5.0. `config` is the configurator's
// reactive state; the fields write to it directly.
import ConfigSection from './ConfigSection.vue'
import FieldRow from './FieldRow.vue'

defineProps({
  config: { type: Object, required: true }
})
</script>

<template>
  <ConfigSection title="Limits & Security">
    <FieldRow label="Max Subscriptions" type="number" v-model="config.maxSubscriptions" hint="per client, default: 1000 (0 = none)" />
    <FieldRow label="Rate Limit" type="number" v-model="config.rateLimit" hint="ops/s per client, default: 1000 (0 = none)" />
    <FieldRow label="Rate Burst" type="number" v-model="config.rateBurst" hint="default: 0 (twice the rate)" />
    <FieldRow label="Max Queued Bytes" type="number" v-model="config.maxQueuedBytes" hint="per WS client, default: 1048576; raise for a collector" />
    <FieldRow label="Max Queued Messages" type="number" v-model="config.maxQueuedMessages" hint="per WS client, default: 256; raise with the bytes for a collector" />
    <template v-if="config.authEnabled">
      <FieldRow label="Admin Port" type="number" v-model="config.adminPort" hint="revoke, registry, journal API on 127.0.0.1; 0 = off" />
      <FieldRow label="Trusted Proxies" v-model="config.trustedProxies" placeholder="10.0.0.0/8, 127.0.0.1" hint="proxies in front of the auth port" />
      <FieldRow label="Token Signing Key" v-model="config.tokenSigningKey" placeholder="/etc/clasp/token.key" hint="signed tokens every relay of a cluster accepts" />
    </template>
    <p v-else class="ps-note">Enable Auth for the admin port, trusted proxies and signed tokens.</p>
  </ConfigSection>
</template>

<style scoped>
.ps-note {
  margin: 0.25rem 0 0;
  font-size: 0.75rem;
  opacity: 0.7;
}
</style>

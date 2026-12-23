<script setup>
import { ref, computed, onMounted } from 'vue'
import { useClasp } from '../../composables/useClasp'
import CodeSnippet from './CodeSnippet.vue'

const { connected, sessionId, settings } = useClasp()

const discoveryEnabled = ref(false)
const serviceName = ref('Playground Client')
const customPort = ref(7330)

// Generate a unique ID for this browser instance
const instanceId = ref('')

onMounted(() => {
  instanceId.value = Math.random().toString(36).substring(2, 10)
})

const mdnsRecord = computed(() => {
  return {
    name: `${serviceName.value}-${instanceId.value}`,
    type: '_clasp._tcp.local.',
    port: customPort.value,
    txt: {
      version: '2',
      name: serviceName.value,
      features: 'pes',
      ws: String(customPort.value),
    },
  }
})

const mdnsRecordFormatted = computed(() => {
  return JSON.stringify(mdnsRecord.value, null, 2)
})

function toggleDiscovery() {
  discoveryEnabled.value = !discoveryEnabled.value
  // In a real implementation, this would register/unregister with mDNS
  // Browsers can't directly use mDNS, but we show the concept
}

function copyConnectionUrl() {
  const url = settings.url || 'ws://localhost:7330'
  navigator.clipboard.writeText(url)
}
</script>

<template>
  <div class="discovery-tab">
    <div class="discovery-header">
      <h3>Service Discovery</h3>
      <p class="hint">
        A CLASP router can announce itself with mDNS/DNS-SD on a local network.
        The CLASP Bridge desktop app finds servers by probing common ports on your machine and network.
      </p>
    </div>

    <div class="discovery-grid">
      <!-- How Discovery Works -->
      <div class="discovery-card full-width">
        <h4>How Discovery Works</h4>

        <div class="flow-diagram">
          <div class="flow-step">
            <div class="step-number">1</div>
            <div class="step-content">
              <div class="step-title">Server Announces</div>
              <div class="step-desc">
                A router started with <code>--announce</code> advertises itself with mDNS on the
                <code>_clasp._tcp.local.</code> service type. The relay does not.
              </div>
            </div>
          </div>

          <div class="flow-arrow">→</div>

          <div class="flow-step">
            <div class="step-number">2</div>
            <div class="step-content">
              <div class="step-title">Client Scans</div>
              <div class="step-desc">
                Rust apps using clasp-discovery browse for <code>_clasp._tcp</code> services
                on the local network.
              </div>
            </div>
          </div>

          <div class="flow-arrow">→</div>

          <div class="flow-step">
            <div class="step-number">3</div>
            <div class="step-content">
              <div class="step-title">Connect</div>
              <div class="step-desc">
                App displays discovered servers with their name, version, and features.
                User selects to connect.
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- mDNS Record Structure -->
      <div class="discovery-card">
        <h4>mDNS Record Structure</h4>
        <p class="card-hint">
          An announcing router publishes a service record with connection details. Features are one letter each: p, e, s, t, g.
        </p>

        <div class="record-config">
          <div class="field">
            <label>Service Name</label>
            <input v-model="serviceName" type="text" placeholder="My CLASP Server" />
          </div>

          <div class="field">
            <label>Port</label>
            <input v-model.number="customPort" type="number" min="1" max="65535" />
          </div>
        </div>

        <div class="record-preview">
          <div class="preview-label">DNS-SD Record</div>
          <pre>{{ mdnsRecordFormatted }}</pre>
        </div>

        <CodeSnippet :code="`# Server side: announce on the LAN
clasp-router --listen 0.0.0.0:${customPort} --announce --name '${serviceName}'

// Client side, in Rust (clasp-discovery): browse for services
let mut discovery = Discovery::new();
let mut events = discovery.start().await?;`" />
      </div>

      <!-- Try Discovery -->
      <div class="discovery-card">
        <h4>Try Discovery</h4>
        <p class="card-hint">
          Use the CLASP desktop app to look for servers on your machine and network.
        </p>

        <div class="try-steps">
          <div class="try-step">
            <span class="step-num">1</span>
            <span>Download and install CLASP Desktop App</span>
          </div>
          <div class="try-step">
            <span class="step-num">2</span>
            <span>Start a local CLASP server (or use the public relay)</span>
          </div>
          <div class="try-step">
            <span class="step-num">3</span>
            <span>In the app, click "Scan" to discover servers</span>
          </div>
          <div class="try-step">
            <span class="step-num">4</span>
            <span>Select a server to connect</span>
          </div>
        </div>

        <div class="current-connection">
          <div class="conn-label">Current Connection URL</div>
          <div class="conn-url">
            <code>{{ settings.url }}</code>
            <button @click="copyConnectionUrl" class="copy-btn">Copy</button>
          </div>
          <p class="conn-hint">
            Share this URL with others to let them connect to the same server.
          </p>
        </div>
      </div>

      <!-- Browser Limitations -->
      <div class="discovery-card">
        <h4>Browser Limitations</h4>
        <p class="card-hint">
          Browsers cannot directly use mDNS for security reasons.
        </p>

        <div class="limitations">
          <div class="limitation warning">
            <div class="limit-icon">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/>
                <line x1="12" y1="9" x2="12" y2="13"/>
                <line x1="12" y1="17" x2="12.01" y2="17"/>
              </svg>
            </div>
            <div class="limit-text">
              <strong>No mDNS Access:</strong> Browsers sandbox network access and cannot browse
              local mDNS services directly.
            </div>
          </div>

          <div class="limitation success">
            <div class="limit-icon">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <polyline points="20 6 9 17 4 12"/>
              </svg>
            </div>
            <div class="limit-text">
              <strong>WebSocket Works:</strong> Once you have a server address, browsers can connect
              via WebSocket just fine.
            </div>
          </div>

          <div class="limitation info">
            <div class="limit-icon">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <circle cx="12" cy="12" r="10"/>
                <line x1="12" y1="16" x2="12" y2="12"/>
                <line x1="12" y1="8" x2="12.01" y2="8"/>
              </svg>
            </div>
            <div class="limit-text">
              <strong>Workaround:</strong> Use the desktop app for discovery, or manually enter
              the server URL in the browser.
            </div>
          </div>
        </div>

        <CodeSnippet :code="`// Ask a relay's rendezvous server (@clasp-to/sdk):
import { discover } from '@clasp-to/sdk';

const servers = await discover({ rendezvousUrl: 'http://relay.example.com:7340' });
// [{ name: 'Studio A', url: 'ws://192.168.1.50:7330' }]

// Or connect to a URL you already have:
const client = await new ClaspBuilder('ws://192.168.1.50:7330')
  .connect();`" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.discovery-tab {
  display: flex;
  flex-direction: column;
  gap: 1.5rem;
}

.discovery-header h3 {
  margin: 0 0 0.5rem;
  font-size: 1rem;
  letter-spacing: 0.15em;
}

.discovery-header .hint {
  margin: 0;
  font-size: 0.85rem;
  opacity: 0.6;
  line-height: 1.5;
}

/* Mobile-first: single column */
.discovery-grid {
  display: grid;
  grid-template-columns: 1fr;
  gap: 1rem;
}

.discovery-card {
  border: 1px solid rgba(0,0,0,0.12);
  padding: 1.2rem;
  background: rgba(255,255,255,0.4);
}

.discovery-card.full-width {
  grid-column: 1 / -1;
}

.discovery-card h4 {
  margin: 0 0 0.5rem;
  font-size: 0.9rem;
  letter-spacing: 0.12em;
}

.card-hint {
  margin: 0 0 1rem;
  font-size: 0.8rem;
  opacity: 0.6;
  line-height: 1.4;
}

/* Flow Diagram - mobile: column layout */
.flow-diagram {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 0.5rem;
  margin-bottom: 1rem;
}

.flow-step {
  flex: 1;
  display: flex;
  gap: 0.8rem;
  padding: 1rem;
  background: rgba(0,0,0,0.03);
  border: 1px solid rgba(0,0,0,0.08);
}

.step-number {
  width: 28px;
  height: 28px;
  background: var(--accent);
  color: white;
  border-radius: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  font-weight: 600;
  font-size: 0.85rem;
  flex-shrink: 0;
}

.step-content {
  flex: 1;
}

.step-title {
  font-weight: 600;
  font-size: 0.85rem;
  margin-bottom: 0.3rem;
}

.step-desc {
  font-size: 0.8rem;
  opacity: 0.7;
  line-height: 1.4;
}

.step-desc code {
  background: rgba(0,0,0,0.06);
  padding: 0.1rem 0.3rem;
  font-size: 0.75rem;
}

/* Flow Arrow - mobile: rotated for vertical flow */
.flow-arrow {
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 1.5rem;
  opacity: 0.3;
  transform: rotate(90deg);
}

/* Record Config - mobile: single column */
.record-config {
  display: grid;
  grid-template-columns: 1fr;
  gap: 1rem;
  margin-bottom: 1rem;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
}

.field label {
  font-size: 0.7rem;
  letter-spacing: 0.1em;
  opacity: 0.6;
}

/* Input - mobile: touch-friendly sizing */
input {
  padding: 0.5rem 0.7rem;
  border: 1px solid rgba(0,0,0,0.15);
  background: rgba(255,255,255,0.5);
  font-family: inherit;
  font-size: 1rem;
  min-height: 44px;
}

input:focus {
  outline: none;
  border-color: var(--accent);
}

.record-preview {
  background: rgba(0,0,0,0.03);
  padding: 0.8rem;
  margin-bottom: 1rem;
}

.preview-label {
  font-size: 0.7rem;
  letter-spacing: 0.1em;
  text-transform: uppercase;
  opacity: 0.5;
  margin-bottom: 0.5rem;
}

.record-preview pre {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.5;
  overflow-x: auto;
}

/* Try Steps */
.try-steps {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  margin-bottom: 1.5rem;
}

.try-step {
  display: flex;
  align-items: center;
  gap: 0.8rem;
  font-size: 0.85rem;
}

.step-num {
  width: 22px;
  height: 22px;
  background: var(--ink);
  color: var(--paper);
  border-radius: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 0.75rem;
  font-weight: 600;
  flex-shrink: 0;
}

.current-connection {
  border: 1px solid rgba(0,0,0,0.1);
  padding: 1rem;
  background: rgba(0,0,0,0.02);
}

.conn-label {
  font-size: 0.7rem;
  letter-spacing: 0.1em;
  text-transform: uppercase;
  opacity: 0.5;
  margin-bottom: 0.5rem;
}

.conn-url {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  margin-bottom: 0.5rem;
}

.conn-url code {
  flex: 1;
  font-size: 0.85rem;
  padding: 0.5rem;
  background: rgba(255,255,255,0.5);
  border: 1px solid rgba(0,0,0,0.1);
}

.copy-btn {
  padding: 0.5rem 0.8rem;
  background: var(--ink);
  color: var(--paper);
  border: none;
  font-family: inherit;
  font-size: 0.75rem;
  cursor: pointer;
  min-height: 44px;
}

.copy-btn:hover {
  background: var(--accent);
}

.conn-hint {
  margin: 0;
  font-size: 0.75rem;
  opacity: 0.5;
}

/* Limitations */
.limitations {
  display: flex;
  flex-direction: column;
  gap: 0.8rem;
  margin-bottom: 1rem;
}

.limitation {
  display: flex;
  gap: 0.8rem;
  padding: 0.8rem;
  background: rgba(0,0,0,0.03);
}

.limit-icon {
  width: 20px;
  height: 20px;
  flex-shrink: 0;
}

.limit-icon svg {
  width: 100%;
  height: 100%;
}

.limitation.warning .limit-icon {
  color: #F59E0B;
}

.limitation.success .limit-icon {
  color: #10B981;
}

.limitation.info .limit-icon {
  color: #3B82F6;
}

.limit-text {
  font-size: 0.8rem;
  line-height: 1.5;
}

.limit-text strong {
  display: block;
  margin-bottom: 0.2rem;
}

/* Tablet and up */
@media (min-width: 768px) {
  .discovery-grid {
    grid-template-columns: repeat(auto-fit, minmax(320px, 1fr));
  }

  .flow-diagram {
    flex-direction: row;
  }

  .flow-arrow {
    transform: none;
    justify-content: initial;
  }

  .record-config {
    grid-template-columns: 2fr 1fr;
  }

  input {
    font-size: 0.85rem;
  }
}
</style>

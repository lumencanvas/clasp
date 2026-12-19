<script setup>
import { computed, ref } from 'vue'
import manifest from 'virtual:docs-manifest'
import DocsSidebar from '../components/DocsSidebar.vue'

const sdkCount = computed(() => manifest.filter(p => p.section === 'sdk').length)
const bridgeCount = computed(() => manifest.filter(p => p.section === 'protocols').length)
const refCount = computed(() => manifest.filter(p => p.section === 'reference').length)

const sidebarOpen = ref(false)
function closeSidebar() { sidebarOpen.value = false }
</script>

<template>
  <div class="docs-layout">
    <div
      class="sidebar-overlay"
      :class="{ visible: sidebarOpen }"
      @click="closeSidebar"
    ></div>

    <DocsSidebar
      current-path="index"
      :class="{ 'mobile-open': sidebarOpen }"
      @navigate="closeSidebar"
    />

    <button
      class="sidebar-toggle"
      @click="sidebarOpen = !sidebarOpen"
      :aria-label="sidebarOpen ? 'Close navigation' : 'Open navigation'"
    >
      {{ sidebarOpen ? '\u2715' : '\u2630' }}
    </button>

  <div class="docs-home">
    <div class="docs-hero">
      <h1>CLASP DOCS</h1>
      <p class="tagline">
        Share live state and events between apps and devices.
        Clients for JavaScript, Python and Rust, and bridges for OSC, MIDI,
        MQTT, DMX, Art-Net, sACN, HTTP and WebSocket.
      </p>
    </div>

    <div class="home-quickstart">
      <h2>QUICK START</h2>
      <pre><code>npm install @clasp-to/core</code></pre>
      <pre><code><span style="opacity:0.5">// connect and send your first signal</span>
import { ClaspBuilder } from '@clasp-to/core'

const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('My App')
  .connect()

client.set('/lights/brightness', 0.8)
client.on('/lights/*', (value, address) =&gt; console.log(address, value))</code></pre>
      <p style="margin-top: 1rem; opacity: 0.7; font-size: 0.85rem;">
        <router-link to="/getting-started/two-browser-tabs">Try it in two browser tabs</router-link> or
        <router-link to="/getting-started/first-connection">follow the full tutorial &rarr;</router-link>
      </p>
    </div>

    <div class="home-sections">
      <router-link to="/getting-started/first-connection" class="home-card">
        <h3>FIRST CONNECTION</h3>
        <p>Send your first signal through CLASP in 5 minutes. A publisher, a subscriber and a router.</p>
      </router-link>

      <router-link to="/sdk/javascript" class="home-card">
        <h3>CLIENT SDKS</h3>
        <p>{{ sdkCount }} SDK guides: JavaScript, Python, Rust, Arduino and embedded.</p>
      </router-link>

      <router-link to="/protocols" class="home-card">
        <h3>PROTOCOL BRIDGES</h3>
        <p>{{ bridgeCount }} bridges: OSC, MIDI, MQTT, Art-Net, DMX, sACN, HTTP, WebSocket.</p>
      </router-link>

      <router-link to="/deployment/relay" class="home-card">
        <h3>DEPLOYMENT</h3>
        <p>Deploy the relay server with Docker. Auth, persistence, federation, rules engine.</p>
      </router-link>

      <router-link to="/auth" class="home-card">
        <h3>AUTH &amp; SECURITY</h3>
        <p>Tokens with scopes, rules for who may write what, end-to-end encrypted rooms.</p>
      </router-link>

      <router-link to="/reference" class="home-card">
        <h3>REFERENCE</h3>
        <p>{{ refCount }} pages: CLI flags, wire protocol, config schemas, full SDK APIs.</p>
      </router-link>
    </div>

    <div class="home-callout">
      <router-link to="/defra" class="callout-link">
        <h2>DEFRADB INTEGRATION</h2>
        <p class="callout-pitch">
          Keep params or the signal history in DefraDB, a peer-to-peer document database.
        </p>
        <div class="callout-features">
          <span>Param storage for a cluster</span>
          <span>Queryable signal history</span>
          <span>Documents as addresses</span>
        </div>
        <p class="callout-action">Read the DefraDB integration guide &rarr;</p>
      </router-link>
    </div>

    <div class="home-quickstart">
      <h2>WHAT CLASP PROVIDES</h2>
      <div class="home-sections" style="margin-bottom: 0;">
        <div>
          <p><strong>Protocol bridges</strong>: OSC, MIDI, MQTT, DMX, Art-Net, sACN, HTTP, WebSocket</p>
          <p><strong>Signal types</strong>: param, event, stream, gesture, timeline</p>
          <p><strong>State management</strong>: revisions, locks, current values for late joiners</p>
          <p><strong>3 SDKs + embedded</strong>: JavaScript, Python, Rust, Arduino</p>
        </div>
        <div>
          <p><strong>Auth &amp; encryption</strong>: scoped tokens, delegated capabilities, end-to-end encryption</p>
          <p><strong>Server features</strong>: rules, app config, snapshots, journal</p>
          <p><strong>Federation</strong>: links relays at separate sites</p>
          <p><strong>Discovery</strong>: mDNS, UDP broadcast, rendezvous server</p>
        </div>
      </div>
    </div>

    <div class="home-quickstart">
      <h2>CHOOSE YOUR PATH</h2>
      <div class="home-sections" style="margin-bottom: 0;">
        <div>
          <p><strong>Web/desktop developer</strong><br/>
            <router-link to="/sdk/javascript">SDK guide</router-link> &rarr;
            <router-link to="/core/state">State</router-link> &rarr;
            <router-link to="/auth">Auth</router-link> &rarr;
            <router-link to="/auth/e2e-encryption">E2E Encryption</router-link>
          </p>
          <p><strong>Creative/live performance</strong><br/>
            <router-link to="/getting-started/first-connection">First Connection</router-link> &rarr;
            <router-link to="/protocols">Bridges</router-link> &rarr;
            <router-link to="/deployment">Deploy</router-link>
          </p>
        </div>
        <div>
          <p><strong>IoT/embedded</strong><br/>
            <router-link to="/sdk/embedded">Embedded SDK</router-link> &rarr;
            <router-link to="/server/discovery">Discovery</router-link> &rarr;
            <router-link to="/server/federation">Federation</router-link>
          </p>
          <p><strong>DevOps</strong><br/>
            <router-link to="/deployment/relay">Relay Server</router-link> &rarr;
            <router-link to="/deployment/docker">Docker</router-link> &rarr;
            <router-link to="/deployment/production-checklist">Checklist</router-link>
          </p>
        </div>
      </div>
    </div>
  </div>
  </div>
</template>

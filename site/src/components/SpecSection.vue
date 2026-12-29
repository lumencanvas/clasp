<script setup>
import { ref } from 'vue'
import CodeBlock from './CodeBlock.vue'
import { versus } from '../lib/benchmarks.js'

const activeSection = ref('quickstart')
const versusColumns = `1.2fr repeat(${versus.headers.length - 1}, 1fr)`

const specSections = ref([
  { id: 'quickstart', title: '0. Quick Start', open: true },
  { id: 'overview', title: '1. What is CLASP?', open: false },
  { id: 'handshake', title: '2. Connection Flow', open: false },
  { id: 'addresses', title: '3. Addresses & Wildcards', open: false },
  { id: 'signals', title: '4. Signal Types', open: false },
  { id: 'messages', title: '5. Message Reference', open: false },
  { id: 'frame', title: '6. Wire Format', open: false },
  { id: 'types', title: '7. Data Types', open: false },
  { id: 'bridges', title: '8. Protocol Bridges', open: false },
  { id: 'timing', title: '9. Clock Sync', open: false },
  { id: 'discovery', title: '10. Discovery', open: false },
  { id: 'security', title: '11. Security', open: false },
  { id: 'federation', title: '12. Federation', open: false },
  { id: 'rules', title: '13. Rules Engine', open: false },
  { id: 'caps', title: '14. Capability Tokens', open: false },
  { id: 'journal', title: '15. Journal & Persistence', open: false },
  { id: 'benchmarks', title: '16. Benchmarks', open: false }
])

function toggleSection(section) {
  section.open = !section.open
  if (section.open) {
    activeSection.value = section.id
  }
}

function scrollToSection(id) {
  const section = specSections.value.find(s => s.id === id)
  if (section) {
    section.open = true
    activeSection.value = id
  }
  document.getElementById(`spec-${id}`)?.scrollIntoView({ behavior: 'smooth' })
}

// Quick start - minimal working example
const quickstartJS = `import { Clasp } from '@clasp-to/core';

// 1. Connect to a CLASP router
const clasp = new Clasp('ws://localhost:7330');
await clasp.connect();

// 2. Listen for changes (pattern matching with wildcards)
clasp.on('/lights/*/brightness', (value, address) => {
  console.log(\`\${address} changed to \${value}\`);
});

// 3. Set a value (automatically synced to all subscribers)
clasp.set('/lights/living-room/brightness', 0.75);

// 4. Emit a one-shot event
clasp.emit('/scene/activate', { name: 'movie-mode' });`

// Connection handshake
const handshakeFlow = `Client                           Server
  |                                |
  |-- WebSocket Connect ---------->|  (ws://host:7330, subprotocol: clasp)
  |                                |
  |-- HELLO ---------------------->|  { version: 1, name: "My App", features: [...] }
  |                                |
  |<--------- WELCOME -------------|  { session: "abc123", time: 1704067200000000 }
  |                                |
  |-- SUBSCRIBE ------------------>|  { pattern: "/lights/**" }
  |                                |
  |<--------- SNAPSHOT ------------|  { params: [{ address: "/lights/1", value: 0.5 }] }
  |                                |
  |-- SET ------------------------>|  { address: "/lights/1", value: 0.8 }
  |                                |
  |<--------- SET (broadcast) -----|  (all subscribers receive this)`

const helloMsg = `// HELLO - sent by client after WebSocket connects
{
  "type": "HELLO",
  "version": 1,
  "name": "My Controller App",
  "features": ["param", "event", "stream"],
  "token": "cpsk_..."              // only for a relay with auth
}`

const welcomeMsg = `// WELCOME - server response with session info
{
  "type": "WELCOME",
  "version": 1,
  "session": "sess_a1b2c3",      // unique session ID
  "name": "CLASP Router",
  "time": 1704067200000000,      // server time in microseconds
  "features": ["param", "event", "stream", "timeline", "gesture", "getid"]
}`

// Address patterns
const addressExamples = `// Addresses are hierarchical paths (like URLs or OSC addresses)
/lights/kitchen/brightness       // specific light
/lights/kitchen/color            // another property
/audio/master/volume             // audio mixer
/midi/default/ch/0/note          // MIDI note (note number in the value)

// Wildcards for subscriptions:
/lights/*/brightness             // * matches one segment
/lights/**                       // ** matches any depth
/midi/*/ch/*/cc/*                // multiple wildcards OK`

// Signal types with clear examples
const signalExamplesParam = `// PARAM: Stateful values that persist and sync
// Use for: faders, toggles, settings, anything with "current state"

clasp.set('/mixer/channel/1/volume', 0.75);

// Server tracks: current value, revision number, last writer
// All subscribers get updates when value changes
// Late joiners receive current state via SNAPSHOT`

const signalExamplesEvent = `// EVENT: One-shot triggers that don't persist
// Use for: button presses, cue triggers, notifications

clasp.emit('/cue/fire', { cueId: 'intro', fadeTime: 2.0 });

// No state stored. A relay can keep events for replay (--replay-pattern)
// Good for: triggers, commands, notifications`

const signalExamplesStream = `// STREAM: High-frequency data (30-60+ Hz)
// Use for: sensor data, audio levels, motion tracking

clasp.stream('/accelerometer/x', 0.342);

// Uses "fire and forget" delivery (no ACK)
// Supports rate limiting and epsilon filtering:
clasp.subscribe('/sensors/**', callback, {
  maxRate: 30,    // max 30 updates/sec
  epsilon: 0.01   // skip changes smaller than 0.01
});`

// Wire format
const frameCode = `┌──────────────────────────────────────────────────────────────────┐
│ CLASP Frame Format (4-12 byte header + payload)                  │
├──────────────────────────────────────────────────────────────────┤
│ Byte 0:    Magic byte 0x53 ('S')                                 │
│ Byte 1:    Flags                                                 │
│            ┌─────┬─────┬─────┬─────┬─────┬─────┬─────┬─────┐    │
│            │  7  │  6  │  5  │  4  │  3  │  2  │  1  │  0  │    │
│            │  QoS (2b) │ TS  │ Enc │ Cmp │ Version (3b)  │    │
│            └─────┴─────┴─────┴─────┴─────┴─────┴─────┴─────┘    │
│ Bytes 2-3: Payload length (uint16 big-endian, max 65535)         │
│ [Optional] Bytes 4-11: Timestamp (uint64 microseconds)           │
│ Payload:   compact binary (version=1) or MessagePack (v=0)    │
└──────────────────────────────────────────────────────────────────┘

Version bits (0-2):
  000 = MessagePack with named keys (older clients; still accepted)
  001 = compact positional binary (current)

QoS bits (6-7), set by the sender from the signal type:
  00 = Fire    (streams, gestures)
  01 = Confirm (params, events)
  10 = Commit  (bundles, timelines)
  They label the message. They do not add retries or deduplication;
  the router acknowledges SET and BUNDLE to clients that want ACKs.`

// Message reference
const setMsg = `// SET - write a param value
{
  "type": "SET",
  "address": "/lights/1/brightness",
  "value": 0.75,
  "revision": 42      // optional: for conflict detection
}`

const subscribeMsg = `// SUBSCRIBE - register for updates matching a pattern
{
  "type": "SUBSCRIBE",
  "id": 1,                          // client-assigned ID for unsubscribe
  "pattern": "/lights/**",          // wildcard pattern
  "types": ["param", "event"],      // optional: filter by signal type
  "options": {
    "max_rate": 30,                 // optional: rate limit
    "epsilon": 0.01                 // optional: ignore tiny changes
  }
}`

const publishMsg = `// PUBLISH - send events, streams, or gestures
{
  "type": "PUBLISH",
  "address": "/cue/fire",
  "signal": "event",                // "event" | "stream" | "gesture"
  "payload": { "cueId": "intro" },  // for events
  "value": 0.75,                    // for streams
  "timestamp": 1704067200000000
}`

const bundleMsg = `// BUNDLE - atomic group of messages, optionally scheduled
{
  "type": "BUNDLE",
  "timestamp": 1704067300000000,    // execute at this time (optional)
  "messages": [
    { "type": "SET", "address": "/light/1/intensity", "value": 1.0 },
    { "type": "SET", "address": "/light/2/intensity", "value": 0.5 },
    { "type": "PUBLISH", "address": "/cue/fire", "signal": "event", "payload": {} }
  ]
}`

// Data types
const dataTypesCode = `// compact binary value types:
Type     Code   Encoding            Example Use
───────────────────────────────────────────────────────────
null     0x00   none                No value
bool     0x01   1 byte              Toggles
i8       0x02   1 byte              Small integers
i16      0x03   2 bytes             Integers
i32      0x04   4 bytes             Integers
i64      0x05   8 bytes             Large integers
f32      0x06   4 bytes             Compact floats
f64      0x07   8 bytes             Most numeric values
string   0x08   u16 length + UTF-8  Labels, names
bytes    0x09   u16 length + data   Binary data
array    0x0A   count + values      Lists
map      0x0B   count + entries     Objects

// In practice, most values are just numbers or simple types:
clasp.set('/volume', 0.8);                    // f64
clasp.set('/mute', true);                     // bool
clasp.set('/label', 'Main Mix');              // string
clasp.set('/color', { r: 255, g: 128, b: 0}); // map`

// Bridges
const bridgesCode = `Protocol bridges translate between CLASP and other protocols.
Each bridge is a CLASP client that speaks both languages.

┌────────────┬───────────────────────────────────────────────────┐
│ Protocol   │ CLASP Address Mapping                             │
├────────────┼───────────────────────────────────────────────────┤
│ MIDI CC    │ /midi/{device}/ch/{channel}/cc/{number} (Param)   │
│ MIDI Note  │ /midi/{device}/ch/{channel}/note        (Event)   │
│ OSC        │ /osc + the OSC path                               │
│ Art-Net    │ /artnet/{universe}/{channel}            (Param)   │
│ DMX        │ /dmx/{universe}/{channel}               (Param)   │
│ MQTT       │ /mqtt/{topic}                           (Param)   │
│ HTTP       │ PUT /api/{path} sets /http/{path}                 │
└────────────┴───────────────────────────────────────────────────┘

Example: MIDI CC 7 on the first channel
         → /midi/default/ch/0/cc/7 (value 0-127)
         Channels are numbered 0-15 as on the wire.`

// Timing
const timingCode = `// The router answers SYNC messages (NTP-style exchange)
Client                           Server
  |                                |
  |-- SYNC { t1 } ---------------->|  t1 = client send time
  |                                |
  |<----- SYNC { t1, t2, t3 } -----|  t2 = server receive
  |        t4 = client receive     |  t3 = server send

// Calculate offset
roundTrip = (t4 - t1) - (t3 - t2)
offset = ((t2 - t1) + (t3 - t4)) / 2

// Use for scheduled bundles:
clasp.bundle([...], { at: clasp.time() + 100000 }); // 100ms from now

// All timestamps in CLASP are microseconds since Unix epoch`

// Discovery
const discoveryCode = `// 1. mDNS (recommended for LAN)
Service type: _clasp._tcp.local
Advertised by: clasp-router --announce, clasp-relay --announce
(built with the announce feature), or a Rust router you embed.

// 2. Rendezvous server (across networks)
clasp-relay --rendezvous-port 7340
Devices register over HTTP and look each other up by tag.

// 3. Manual / QR code
For browsers (can't do mDNS/UDP) or WAN connections,
provide the WebSocket URL directly: wss://example.com:7330`

// Security
const securityCode = `### 1. Open (default)
   No auth: anyone who can reach the port can read and write.
   Use it only on a network you trust.

### 2. Encrypted transport
   clasp-relay --ws-tls --cert cert.pem --key key.pem   (wss://)
   Or put a reverse proxy in front. QUIC is always encrypted.

### 3. Tokens
   clasp-relay --auth-port 7350 --app-config app.json
   Users log in, register or join as guests over HTTP and get a
   token whose scopes come from the app config:

   const client = await new ClaspBuilder('wss://venue.example.com')
     .withToken(token)
     .connect();

   read:/lights/**    subscribe to and get these addresses
   write:/lights/**   set and publish to them (does not include read)
   admin:/**          everything

### 4. Capability tokens
   Ed25519 tokens you mint offline and can delegate with narrower
   scopes. See section 14.`

// Federation
const federationCode = `Each site runs its own relay and owns a namespace. A hub joins them.

  Site A (leaf)          Hub            Site B (leaf)
  owns /site-a/**  <-->  relay  <-->  owns /site-b/**

# Hub (relay built with the federation feature)
clasp-relay

# Site A
clasp-relay \\
  --federation-hub ws://hub:7330 \\
  --federation-id site-a \\
  --federation-namespace "/site-a/**"

Clients connect to their local relay and can read and subscribe to
the other site's addresses.`

// Rules engine
const rulesCode = `// clasp-relay --rules rules.json
// When the stage goes dark during a live show, bring up the house lights.
{
  "rules": [
    {
      "id": "house-lights",
      "trigger": {
        "type": "on_threshold",
        "address": "/stage/brightness",
        "below": 0.1
      },
      "conditions": [
        { "address": "/show/mode", "op": "eq", "value": "live" }
      ],
      "actions": [
        { "type": "set", "address": "/house/lights", "value": 1.0 }
      ],
      "cooldown": 5
    }
  ]
}

Triggers:    on_change, on_threshold, on_event, on_interval
Conditions:  eq, ne, gt, gte, lt, lte (all must hold)
Actions:     set, publish, set_from_trigger, delay
Transforms:  scale, clamp, threshold, invert`

// Capability tokens
const capsCode = `## Capability Tokens

UCAN-inspired Ed25519 delegatable authorization tokens.

### Structure
  Issuer:     Ed25519 public key of token creator
  Audience:   Public key the token is granted to (none = bearer token)
  Subject:    Identity the token acts for (optional)
  Scopes:     List of action:pattern permissions
  Expiration: Unix timestamp (seconds)
  Proofs:     One link per ancestor (for chains)

### Bearer Tokens and Grants
  Bearer (no audience): presented to a relay; cannot be delegated
  Grant (audience):     refused by a relay; only the holder of the
                        audience key can delegate from it

### Scope Attenuation
  Parent: admin:/**
  Child:  write:/lights/**     (valid, narrower)
  Parent: write:/lights/**
  Child:  write:/lights/zone1/**  (valid, narrower)
  Child:  write:/audio/**         (invalid, not covered)

### Actions
  - admin: everything read and write allow, plus admin APIs
  - write: set params, publish signals
  - read:  subscribe, get values
  Delegation: admin covers any action; write covers only write;
  read covers only read.

### Delegation Chains
  Root grant (admin:/**, granted to the admin's key)
    -> Operator grant (write:/lights/**, granted to the operator's key)
      -> Panel token (write:/lights/zone1/**, bearer)

  Chain depth limit: configurable (default: 5)
  Expiration clamping: child cannot outlive parent
  Subject: set by the root token, unchanged through the chain

### Wire Format
  cap_<base64url(msgpack({
    version, issuer, audience, scopes, expires_at,
    nonce, proofs, signature, subject
  }))>

### Verification
  1. Decode; refuse a token with an audience (a grant)
  2. Walk the chain to a trusted root
  3. Verify every signature, and that each link was granted
     to the key that signed the next token
  4. Verify each token's scopes are covered by its parent's
  5. Check expiry: the earliest in the chain wins`

// Journal & persistence
const journalCode = `By default state lives in memory. Two ways to keep it:

# Snapshots: write all params to a file every 30 seconds
clasp-relay --persist ./state.json --persist-interval 30

# Journal: record every SET and PUBLISH in SQLite
clasp-relay --journal ./journal.db

The journal keeps the newest 1,000,000 entries by default
(--journal-max-entries). On restart the relay restores params from
the journal's snapshot plus every SET recorded since.

A client reads history with REPLAY (0x24): an address pattern and an
optional time range.`

// Message catalog
const messages = [
  { name: 'HELLO', code: '0x01', desc: 'Client introduction with name, version, features' },
  { name: 'WELCOME', code: '0x02', desc: 'Server response with session ID and server time' },
  { name: 'SUBSCRIBE', code: '0x10', desc: 'Register for updates matching a pattern' },
  { name: 'UNSUBSCRIBE', code: '0x11', desc: 'Remove a subscription by ID' },
  { name: 'SET', code: '0x21', desc: 'Write a param value' },
  { name: 'GET', code: '0x22', desc: 'Request current value of an address' },
  { name: 'SNAPSHOT', code: '0x23', desc: 'Bulk response with multiple param values' },
  { name: 'REPLAY', code: '0x24', desc: 'Request journal entries for a pattern and time range' },
  { name: 'LOGGED', code: '0x25', desc: 'A logged event with its position in the event log, for resumable subscriptions' },
  { name: 'PUBLISH', code: '0x20', desc: 'Send event, stream, or gesture' },
  { name: 'BUNDLE', code: '0x30', desc: 'Atomic group of messages, optionally scheduled' },
  { name: 'SYNC', code: '0x40', desc: 'Clock synchronization (NTP-style)' },
  { name: 'PING/PONG', code: '0x41/42', desc: 'Keep-alive and latency measurement' },
  { name: 'ACK', code: '0x50', desc: 'Delivery confirmation' },
  { name: 'ERROR', code: '0x51', desc: 'Error response with code and message' }
]

// Signal type definitions
const signalTypes = [
  { name: 'Param', qos: 'Confirm', persist: 'Yes', desc: 'Stateful values (faders, settings). Changes sync to all subscribers. Revision-tracked.' },
  { name: 'Event', qos: 'Confirm', persist: 'No', desc: 'One-shot triggers (button press, cue fire). Not stored unless the relay keeps a replay log.' },
  { name: 'Stream', qos: 'Fire', persist: 'No', desc: 'High-rate data (30-60+ Hz). Rate-limited. Lossy but fast.' },
  { name: 'Gesture', qos: 'Fire', persist: 'No', desc: 'Phased input (start/move/end). For touch, pen, mouse drag.' },
  { name: 'Timeline', qos: 'Commit', persist: 'No', desc: 'Automation lanes. Time-indexed keyframes for playback.' }
]

// What each protocol does by itself. OSC and MQTT are specifications, and
// products built on them often add some of these.
const features = [
  { feature: 'Current value for late joiners', values: ['Yes', 'No', 'Retained'] },
  { feature: 'Revisions and locks on shared values', values: ['Yes', 'No', 'No'] },
  { feature: 'Typed signals (value, event, stream, ...)', values: ['Yes', 'No', 'No'] },
  { feature: 'Wildcards', values: ['Subscribe', 'Dispatch', 'Subscribe'] },
  { feature: 'Scheduled messages on a shared clock', values: ['Yes', 'Time tags', 'No'] },
  { feature: 'Redelivery (QoS 1 and 2)', values: ['No', 'No', 'Yes'] },
  { feature: 'Runs on very small devices', values: ['Limited', 'Yes', 'Yes'] }
]
</script>

<template>
  <section class="section" id="spec">
    <h2>FULL SPEC</h2>

    <div class="spec-wrap">
      <aside class="spec-toc">
        <div class="toc-title">CONTENTS</div>
        <a
          v-for="section in specSections"
          :key="section.id"
          :class="{ active: activeSection === section.id }"
          @click="scrollToSection(section.id)"
        >
          {{ section.title }}
        </a>
      </aside>

      <article class="spec-body">
        <!-- 0. Quick Start -->
        <section
          :id="`spec-quickstart`"
          class="spec-section"
          :class="{ open: specSections[0].open }"
        >
          <h3 @click="toggleSection(specSections[0])">0. Quick Start</h3>
          <div class="spec-content">
            <p>Get a working CLASP connection in 10 lines of JavaScript:</p>
            <CodeBlock :code="quickstartJS" language="javascript" />
            <p style="margin-top: 1rem;">That's it. The client handles the handshake, state sync, and reconnection automatically.</p>
          </div>
        </section>

        <!-- 1. What is CLASP -->
        <section
          :id="`spec-overview`"
          class="spec-section"
          :class="{ open: specSections[1].open }"
        >
          <h3 @click="toggleSection(specSections[1])">1. What is CLASP?</h3>
          <div class="spec-content">
            <p>CLASP is a <b>protocol bridge</b> for connected devices. It connects MIDI controllers, OSC apps, DMX lights, Art-Net fixtures, MQTT sensors, WebSocket interfaces, and PLCs and meters over industrial protocols (Modbus, OPC UA, S7, BACnet and more) through a single unified address space.</p>

            <p style="margin-top: 1rem;">Under the hood, it's a <b>pub/sub protocol</b> (like MQTT) optimized for real-time media. What sets it apart is that it <b>bridges the gear you already have</b>: with a rule that maps one address to another, your TouchOSC tablet can control your DMX lights while your MIDI controller adjusts your VJ software.</p>

            <p style="margin-top: 1rem;"><b>Core concepts:</b></p>
            <ul>
              <li><b>Router:</b> Central server that routes messages between clients (like an MQTT broker)</li>
              <li><b>Addresses:</b> Hierarchical paths like <code>/lights/kitchen/brightness</code></li>
              <li><b>Signals:</b> Five types: Param (stateful), Event (one-shot), Stream (high-rate), Gesture (phased input), Timeline (automation)</li>
              <li><b>Wildcards:</b> Subscribe to patterns: <code>/lights/*</code> or <code>/lights/**</code></li>
            </ul>

            <p style="margin-top: 1rem;"><b>Why not just use OSC/MIDI/MQTT directly?</b></p>
            <ul>
              <li><b>vs OSC:</b> CLASP has state. Late-joining clients get current values, not just future changes.</li>
              <li><b>vs MIDI:</b> CLASP has meaningful addresses (not channel/CC numbers) and works over networks.</li>
              <li><b>vs MQTT:</b> CLASP has typed signals, conflict handling for shared values, clock sync for scheduled changes, and bridges to stage protocols. MQTT is the better choice for very large fleets of tiny, mostly idle devices.</li>
            </ul>

            <p style="margin-top: 1rem;">You don't have to choose. CLASP bridges them all. Keep using your existing gear and software.</p>
          </div>
        </section>

        <!-- 2. Connection Flow -->
        <section
          :id="`spec-handshake`"
          class="spec-section"
          :class="{ open: specSections[2].open }"
        >
          <h3 @click="toggleSection(specSections[2])">2. Connection Flow</h3>
          <div class="spec-content">
            <p>The complete sequence from connect to receiving data:</p>
            <CodeBlock :code="handshakeFlow" language="plaintext" />

            <p style="margin-top: 1rem;"><b>HELLO message (client sends first):</b></p>
            <CodeBlock :code="helloMsg" language="json" />

            <p style="margin-top: 1rem;"><b>WELCOME message (server response):</b></p>
            <CodeBlock :code="welcomeMsg" language="json" />

            <p style="margin-top: 1rem;"><b>Key points:</b></p>
            <ul>
              <li>WebSocket subprotocol is <code>clasp</code></li>
              <li>Default port is <code>7330</code></li>
              <li>Server time is in <b>microseconds</b> (not milliseconds)</li>
              <li>After WELCOME, you can immediately SUBSCRIBE and start sending</li>
            </ul>
          </div>
        </section>

        <!-- 3. Addresses & Wildcards -->
        <section
          :id="`spec-addresses`"
          class="spec-section"
          :class="{ open: specSections[3].open }"
        >
          <h3 @click="toggleSection(specSections[3])">3. Addresses & Wildcards</h3>
          <div class="spec-content">
            <p>Addresses are slash-separated paths, like URLs or file paths:</p>
            <CodeBlock :code="addressExamples" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Wildcard rules:</b></p>
            <ul>
              <li><code>*</code> matches exactly one path segment (like <code>[^/]+</code> regex)</li>
              <li><code>**</code> at the end matches one or more segments, so <code>/lights/**</code> does not match <code>/lights</code> itself. In the middle it matches zero or more</li>
              <li>Wildcards work in subscriptions and token scopes, not in SET/PUBLISH addresses</li>
            </ul>

            <p style="margin-top: 1rem;"><b>Examples:</b></p>
            <ul>
              <li><code>/lights/*/brightness</code> matches <code>/lights/kitchen/brightness</code> and <code>/lights/bedroom/brightness</code></li>
              <li><code>/lights/**</code> matches <code>/lights/kitchen</code>, <code>/lights/kitchen/brightness</code>, and <code>/lights/kitchen/color/r</code></li>
              <li><code>/midi/*/ch/*/cc/*</code> matches any MIDI CC from any device on any channel</li>
            </ul>
          </div>
        </section>

        <!-- 4. Signal Types -->
        <section
          :id="`spec-signals`"
          class="spec-section"
          :class="{ open: specSections[4].open }"
        >
          <h3 @click="toggleSection(specSections[4])">4. Signal Types</h3>
          <div class="spec-content">
            <p>CLASP has five signal types, each optimized for different use cases:</p>

            <div class="table">
              <div class="row head">
                <div>Type</div>
                <div>QoS</div>
                <div>State</div>
                <div>Use Case</div>
              </div>
              <div class="row" v-for="sig in signalTypes" :key="sig.name">
                <div><b>{{ sig.name }}</b></div>
                <div>{{ sig.qos }}</div>
                <div>{{ sig.persist }}</div>
                <div>{{ sig.desc }}</div>
              </div>
            </div>

            <p style="margin-top: 1.5rem;"><b>Param (most common):</b></p>
            <CodeBlock :code="signalExamplesParam" language="javascript" />

            <p style="margin-top: 1rem;"><b>Event:</b></p>
            <CodeBlock :code="signalExamplesEvent" language="javascript" />

            <p style="margin-top: 1rem;"><b>Stream:</b></p>
            <CodeBlock :code="signalExamplesStream" language="javascript" />
          </div>
        </section>

        <!-- 5. Message Reference -->
        <section
          :id="`spec-messages`"
          class="spec-section"
          :class="{ open: specSections[5].open }"
        >
          <h3 @click="toggleSection(specSections[5])">5. Message Reference</h3>
          <div class="spec-content">
            <p>All messages start with a <code>type</code> byte (compact binary) or <code>type</code> field (legacy MessagePack):</p>

            <div class="table">
              <div class="row head">
                <div>Message</div>
                <div>Code</div>
                <div>Description</div>
              </div>
              <div class="row" v-for="msg in messages" :key="msg.name">
                <div><b>{{ msg.name }}</b></div>
                <div><code>{{ msg.code }}</code></div>
                <div>{{ msg.desc }}</div>
              </div>
            </div>

            <p style="margin-top: 1.5rem;"><b>SET message:</b></p>
            <CodeBlock :code="setMsg" language="json" />

            <p style="margin-top: 1rem;"><b>SUBSCRIBE message:</b></p>
            <CodeBlock :code="subscribeMsg" language="json" />

            <p style="margin-top: 1rem;"><b>PUBLISH message:</b></p>
            <CodeBlock :code="publishMsg" language="json" />

            <p style="margin-top: 1rem;"><b>BUNDLE message:</b></p>
            <CodeBlock :code="bundleMsg" language="json" />
          </div>
        </section>

        <!-- 6. Wire Format -->
        <section
          :id="`spec-frame`"
          class="spec-section"
          :class="{ open: specSections[6].open }"
        >
          <h3 @click="toggleSection(specSections[6])">6. Wire Format</h3>
          <div class="spec-content">
            <p>Each CLASP message is wrapped in a binary frame:</p>
            <CodeBlock :code="frameCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Implementation notes:</b></p>
            <ul>
              <li>Minimum frame size: 4 bytes (header) + 1 byte (payload) = 5 bytes</li>
              <li>Maximum payload: 65535 bytes (larger data should be chunked)</li>
              <li>The compressed and encrypted flag bits are reserved; no client or router sets them today</li>
            </ul>
          </div>
        </section>

        <!-- 7. Data Types -->
        <section
          :id="`spec-types`"
          class="spec-section"
          :class="{ open: specSections[7].open }"
        >
          <h3 @click="toggleSection(specSections[7])">7. Data Types</h3>
          <div class="spec-content">
            <p>Values use compact binary encoding (smaller than MessagePack with named keys). Most of the time you'll just use numbers, strings, and objects:</p>
            <CodeBlock :code="dataTypesCode" language="plaintext" />
          </div>
        </section>

        <!-- 8. Protocol Bridges -->
        <section
          :id="`spec-bridges`"
          class="spec-section"
          :class="{ open: specSections[8].open }"
        >
          <h3 @click="toggleSection(specSections[8])">8. Protocol Bridges</h3>
          <div class="spec-content">
            <CodeBlock :code="bridgesCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Implemented bridges:</b></p>
            <ul>
              <li><b>OSC:</b> both directions, bundles</li>
              <li><b>MIDI:</b> CC, notes, program change, pitchbend (via midir)</li>
              <li><b>Art-Net:</b> Multiple universes, polling, delta detection</li>
              <li><b>DMX:</b> output through ENTTEC Pro and Open DMX USB adapters</li>
              <li><b>sACN:</b> send and receive, multiple universes</li>
              <li><b>MQTT:</b> 3.1.1, TLS support</li>
              <li><b>WebSocket:</b> Generic JSON bridge</li>
              <li><b>HTTP:</b> REST API for request/response patterns</li>
            </ul>
          </div>
        </section>

        <!-- 9. Clock Sync -->
        <section
          :id="`spec-timing`"
          class="spec-section"
          :class="{ open: specSections[9].open }"
        >
          <h3 @click="toggleSection(specSections[9])">9. Clock Sync</h3>
          <div class="spec-content">
            <p>The router answers NTP-style SYNC messages, so a client can estimate how far its clock is from the router's:</p>
            <CodeBlock :code="timingCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>When to use timestamps:</b></p>
            <ul>
              <li>Scheduled bundles (execute at a specific time)</li>
              <li>Stream data (for interpolation/buffering)</li>
              <li>Gesture events (for latency compensation)</li>
            </ul>
            <p>The JavaScript, Python and Rust clients do not send SYNC. They take the offset from the server time in WELCOME, which is off by the one-way network delay.</p>
          </div>
        </section>

        <!-- 10. Discovery -->
        <section
          :id="`spec-discovery`"
          class="spec-section"
          :class="{ open: specSections[10].open }"
        >
          <h3 @click="toggleSection(specSections[10])">10. Discovery</h3>
          <div class="spec-content">
            <p>Three ways to find a CLASP router:</p>
            <CodeBlock :code="discoveryCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Browser limitations:</b> Browsers can't do mDNS or UDP. Use manual URL entry, QR codes, or a companion app that discovers and shares the URL.</p>
          </div>
        </section>

        <!-- 11. Security -->
        <section
          :id="`spec-security`"
          class="spec-section"
          :class="{ open: specSections[11].open }"
        >
          <h3 @click="toggleSection(specSections[11])">11. Security</h3>
          <div class="spec-content">
            <CodeBlock :code="securityCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Recommendations:</b></p>
            <ul>
              <li>On your own machine: open mode is fine</li>
              <li>On a shared network: turn on auth</li>
              <li>On the internet: <code>wss://</code>, auth, and an app config that limits what each user can touch. Follow the <a href="https://docs.clasp.to/deployment/production-checklist">production checklist</a></li>
            </ul>
          </div>
        </section>

        <!-- 12. Federation -->
        <section
          :id="`spec-federation`"
          class="spec-section"
          :class="{ open: specSections[12].open }"
        >
          <h3 @click="toggleSection(specSections[12])">12. Federation</h3>
          <div class="spec-content">
            <p>Multi-site state synchronization using hub/leaf topology:</p>
            <CodeBlock :code="federationCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Key properties:</b></p>
            <ul>
              <li>Each site keeps working on its own if the link to the hub drops, and catches up when it returns</li>
              <li>Namespace ownership keeps two sites from writing the same addresses</li>
              <li>Details and authentication: <a href="https://docs.clasp.to/server/federation">Federation</a></li>
            </ul>
          </div>
        </section>

        <!-- 13. Rules Engine -->
        <section
          :id="`spec-rules`"
          class="spec-section"
          :class="{ open: specSections[13].open }"
        >
          <h3 @click="toggleSection(specSections[13])">13. Rules Engine</h3>
          <div class="spec-content">
            <p>Server-side reactive automation with triggers, conditions, and actions:</p>
            <CodeBlock :code="rulesCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Safety guarantees:</b></p>
            <ul>
              <li>Origin tagging prevents feedback loops between rules</li>
              <li>Configurable cooldown between re-triggers</li>
              <li>Full format: <a href="https://docs.clasp.to/reference/rules-schema">Rules schema</a></li>
            </ul>
          </div>
        </section>

        <!-- 14. Capability Tokens -->
        <section
          :id="`spec-caps`"
          class="spec-section"
          :class="{ open: specSections[14].open }"
        >
          <h3 @click="toggleSection(specSections[14])">14. Capability Tokens</h3>
          <div class="spec-content">
            <p>UCAN-inspired Ed25519 delegatable authorization tokens:</p>
            <CodeBlock :code="capsCode" language="plaintext" />

            <p style="margin-top: 1rem;"><b>Key properties:</b></p>
            <ul>
              <li>Delegation chains: parent can issue child tokens with narrower scope</li>
              <li>Scope attenuation: child can only restrict, never expand permissions</li>
              <li>Expiration clamping: child tokens cannot outlive their parent</li>
              <li>Bearer tokens are presented; grants (tokens with an audience) are delegated by the audience key holder only</li>
            </ul>
          </div>
        </section>

        <!-- 15. Journal & Persistence -->
        <section
          :id="`spec-journal`"
          class="spec-section"
          :class="{ open: specSections[15].open }"
        >
          <h3 @click="toggleSection(specSections[15])">15. Journal & Persistence</h3>
          <div class="spec-content">
            <p>Keep state across restarts and read back recent history:</p>
            <CodeBlock :code="journalCode" language="plaintext" />

            <p style="margin-top: 1rem;">More in <a href="https://docs.clasp.to/server/persistence">Persistence</a>.</p>
          </div>
        </section>

        <!-- 16. Benchmarks -->
        <section
          :id="`spec-benchmarks`"
          class="spec-section"
          :class="{ open: specSections[16].open }"
        >
          <h3 @click="toggleSection(specSections[16])">16. Benchmarks</h3>
          <div class="spec-content">
            <p class="bench-intro">What CLASP does that the protocols it bridges do not, and the other way round:</p>

            <div class="feature-table">
              <div class="feature-row header">
                <span>Feature</span>
                <span>CLASP</span>
                <span>OSC</span>
                <span>MQTT</span>
              </div>
              <div class="feature-row" v-for="f in features" :key="f.feature">
                <span>{{ f.feature }}</span>
                <span v-for="(v, i) in f.values" :key="i" :class="{ yes: v === 'Yes' }">{{ v }}</span>
              </div>
            </div>

            <p style="margin-top: 1.5rem;"><b>Against other servers</b> (one 2 vCPU droplet, the same load, share delivered and p99 latency):</p>

            <div class="feature-table">
              <div class="feature-row header" :style="{ gridTemplateColumns: versusColumns }">
                <span v-for="h in versus.headers" :key="h">{{ h }}</span>
              </div>
              <div class="feature-row" v-for="r in versus.rows" :key="r.server" :style="{ gridTemplateColumns: versusColumns }">
                <span>{{ r.server }}</span>
                <span v-for="(v, i) in r.values" :key="i" :class="{ yes: r.best }">{{ v }}</span>
              </div>
            </div>

            <p class="bench-note">
              CLASP delivered everything in the fan-out and room tests, and 99.95% in fan-in, where Mosquitto and Centrifugo lost nothing. Mosquitto needs a fourteenth of the memory per idle client. On a $6 droplet one relay holds 25,000 idle clients and delivers 49,000 room messages a second at p99 38 ms. <a :href="versus.link" target="_blank" rel="noopener">Results and method</a>
            </p>

            <p class="bench-run">
              Run them yourself: <code>tools/clasp-bench/rig/stage-v2.sh</code>
            </p>
          </div>
        </section>
      </article>
    </div>
  </section>
</template>

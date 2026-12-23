<script setup>
import { ref, computed } from 'vue'
import { useScrollAnimation } from '../../composables/useScrollAnimation.js'

const sectionRef = ref(null)
useScrollAnimation(sectionRef)

const activeTab = ref('param')

const signalData = {
  param: {
    label: 'Param',
    desc: 'Stateful. The router remembers the last value. Late joiners get current state automatically.',
    json: `{
  "type": "SET",
  "address": "/lights/kitchen/brightness",
  "value": 0.75,
  "revision": 42
}`,
    use: 'Faders, color pickers, toggles, any persistent control value.'
  },
  event: {
    label: 'Event',
    desc: 'Fire-and-forget. No state stored. If nobody is listening, the message is lost, unless the relay keeps a replay log for it.',
    json: `{
  "type": "PUBLISH",
  "address": "/cue/fire",
  "signal": "event",
  "payload": { "cueId": "intro", "fadeTime": 2.0 }
}`,
    use: 'Button presses, cue triggers, one-shot actions.'
  },
  stream: {
    label: 'Stream',
    desc: 'High-rate data sent as fast as possible. No acknowledgment, no state. Optimized for throughput.',
    json: `{
  "type": "PUBLISH",
  "address": "/sensors/accelerometer/x",
  "signal": "stream",
  "value": 0.342
}`,
    use: 'Sensor data, audio levels, motion tracking at 60Hz+.'
  },
  gesture: {
    label: 'Gesture',
    desc: 'Phased input: start, move, end. During a drag the router sends subscribers at most one move per coalescing interval (16 ms by default), and always the start and the end.',
    json: `{
  "type": "PUBLISH",
  "address": "/touch/1",
  "signal": "gesture",
  "id": 1,
  "phase": "move",
  "payload": { "x": 0.5, "y": 0.3 }
}`,
    use: 'Touch drags, fader sweeps, pen strokes.'
  },
  timeline: {
    label: 'Timeline',
    desc: 'Keyframes with times in microseconds from a start time on the router clock, sent as one message. Each subscriber plays it; the router does not. To fire several cues at one moment, send a BUNDLE with a timestamp instead.',
    json: `{
  "type": "PUBLISH",
  "address": "/lights/front/intensity",
  "signal": "timeline",
  "value": {
    "keyframes": [
      { "time": 0, "value": 0.0, "easing": "linear" },
      { "time": 2000000, "value": 1.0, "easing": "ease-out" }
    ],
    "loop": false,
    "start_time": 1706745600000000
  }
}`,
    use: 'Light fades, automation lanes, timed animation curves.'
  }
}

const current = computed(() => signalData[activeTab.value])
</script>

<template>
  <section class="explainer-section demo-section" ref="sectionRef">
    <div class="explainer-inner">
      <h2 class="fade-in">See the Signals</h2>

      <div class="demo-tabs fade-in">
        <button
          v-for="(data, key) in signalData"
          :key="key"
          class="demo-tab"
          :class="{ active: activeTab === key }"
          @click="activeTab = key"
        >
          {{ data.label }}
        </button>
      </div>

      <div class="demo-content fade-in">
        <div class="demo-explain">
          <h3>{{ current.label }}</h3>
          <p>{{ current.desc }}</p>
          <p class="use-case"><strong>Use cases:</strong> {{ current.use }}</p>
        </div>
        <div class="demo-code">
          <pre><code>{{ current.json }}</code></pre>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.demo-section {
  background: #1a1a1a;
  color: #fff;
}

h2 {
  font-size: clamp(1.8rem, 4vw, 3rem);
  text-align: center;
  margin-bottom: 2rem;
  color: #fff;
}

.demo-tabs {
  display: flex;
  justify-content: center;
  gap: 0.5rem;
  margin-bottom: 2rem;
  flex-wrap: wrap;
}

.demo-tab {
  background: transparent;
  border: 1px solid rgba(255,255,255,0.3);
  color: rgba(255,255,255,0.7);
  padding: 0.6rem 1.2rem;
  font-family: 'Space Mono', monospace;
  font-size: 0.85rem;
  letter-spacing: 0.1em;
  cursor: pointer;
  transition: all 0.2s ease;
}

.demo-tab:hover {
  border-color: rgba(255,255,255,0.6);
  color: #fff;
}

.demo-tab.active {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}

.demo-content {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 2rem;
  max-width: 900px;
  margin: 0 auto;
}

.demo-explain h3 {
  font-size: 1.2rem;
  letter-spacing: 0.15em;
  margin-bottom: 0.75rem;
  color: var(--accent);
}

.demo-explain p {
  line-height: 1.7;
  opacity: 0.85;
  margin-bottom: 1rem;
}

.use-case {
  font-size: 0.9rem;
  opacity: 0.7 !important;
}

.use-case strong {
  color: var(--accent);
}

.demo-code {
  min-width: 0;
}

.demo-code pre {
  background: rgba(255,255,255,0.05);
  border: 1px solid rgba(255,255,255,0.1);
  padding: 1.25rem;
  border-radius: 0;
  overflow-x: auto;
  margin: 0;
}

.demo-code code {
  color: rgba(255,255,255,0.9);
  font-family: 'JetBrains Mono', monospace;
  font-size: 0.8rem;
  line-height: 1.6;
  word-break: break-all;
  white-space: pre-wrap;
}

@media (max-width: 768px) {
  .demo-content {
    grid-template-columns: 1fr;
  }

  .demo-code code {
    font-size: 0.7rem;
  }

  .demo-explain p {
    font-size: 0.9rem;
  }
}
</style>

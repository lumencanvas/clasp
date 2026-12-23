<script setup>
import { ref } from 'vue'
import { useScrollAnimation } from '../../composables/useScrollAnimation.js'
import { serverStats, versus, resultsLink } from '../../lib/benchmarks.js'

const sectionRef = ref(null)
useScrollAnimation(sectionRef)

const activeTab = ref('servers')

const tabs = [
  { id: 'servers', label: 'On a $6 Server' },
  { id: 'versus', label: 'Versus Others' }
]

const versusColumns = `1.2fr repeat(${versus.headers.length - 1}, 1fr)`
</script>

<template>
  <section class="explainer-section latency-section" ref="sectionRef">
    <div class="explainer-inner">
      <h2 class="fade-in">Performance</h2>
      <p class="subtitle fade-in">
        Measured in December 2026 on DigitalOcean droplets with CLASP 5.0. The rig, the method and the raw results are in the repository.
      </p>

      <div class="perf-tabs fade-in">
        <button
          v-for="tab in tabs"
          :key="tab.id"
          class="perf-tab"
          :class="{ active: activeTab === tab.id }"
          @click="activeTab = tab.id"
        >
          {{ tab.label }}
        </button>
      </div>

      <!-- Servers tab -->
      <div v-show="activeTab === 'servers'" class="tab-content">
        <div class="stat-grid">
          <div v-for="stat in serverStats" :key="stat.label" class="stat-card stagger">
            <div class="stat-value">{{ stat.value }}</div>
            <div class="stat-label">{{ stat.label }}</div>
            <div class="stat-detail">{{ stat.detail }}</div>
          </div>
        </div>
      </div>

      <!-- Versus tab -->
      <div v-show="activeTab === 'versus'" class="tab-content">
        <p class="tab-intro">The same load against each server on one 2 vCPU, 4 GB droplet, each with its defaults. Share of messages delivered and p99 latency. CLASP was the only one to deliver everything in both fan-out and rooms. In fan-in it lost 0.05%, where Centrifugo and Mosquitto lost nothing, and Mosquitto needs far less memory per client.</p>
        <div class="compare-table">
          <div class="table-header" :style="{ gridTemplateColumns: versusColumns }">
            <div v-for="h in versus.headers" :key="h" class="th">{{ h }}</div>
          </div>
          <div v-for="row in versus.rows" :key="row.server" class="table-row stagger" :style="{ gridTemplateColumns: versusColumns }">
            <div class="td label-cell">{{ row.server }}</div>
            <div v-for="(val, i) in row.values" :key="i" class="td mono-cell" :class="{ accent: row.best }">{{ val }}</div>
          </div>
        </div>
      </div>

      <p class="caveat fade-in">
        <a :href="resultsLink" target="_blank" rel="noopener">Results and method</a>
      </p>
    </div>
  </section>
</template>

<style scoped>
.latency-section {
  background: #1a1a1a;
  color: #fff;
}

h2 {
  font-size: clamp(1.8rem, 4vw, 3rem);
  text-align: center;
  margin-bottom: 1rem;
  color: #fff;
}

.subtitle {
  text-align: center;
  max-width: 600px;
  margin: 0 auto 2rem;
  font-size: 1.05rem;
  line-height: 1.6;
  opacity: 0.7;
}

/* Tabs */
.perf-tabs {
  display: flex;
  justify-content: center;
  gap: 0.35rem;
  margin-bottom: 2rem;
  flex-wrap: wrap;
}

.perf-tab {
  background: transparent;
  border: 1px solid rgba(255,255,255,0.2);
  color: rgba(255,255,255,0.6);
  padding: 0.5rem 1.2rem;
  font-family: 'Space Mono', monospace;
  font-size: 0.8rem;
  letter-spacing: 0.08em;
  cursor: pointer;
  transition: all 0.12s ease;
}

.perf-tab:hover {
  border-color: rgba(255,255,255,0.5);
  color: #fff;
}

.perf-tab.active {
  background: rgba(255,255,255,0.95);
  border-color: rgba(255,255,255,0.95);
  color: #1a1a1a;
}

.tab-content {
  max-width: 900px;
  margin: 0 auto;
}

.tab-intro {
  text-align: center;
  font-size: 0.9rem;
  opacity: 0.6;
  margin-bottom: 1.5rem;
  line-height: 1.5;
}

/* Latency stat grid */
.stat-grid {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 1rem;
}

.stat-card {
  padding: 1.5rem;
  border: 1px solid rgba(255,255,255,0.12);
  background: rgba(255,255,255,0.03);
  text-align: center;
  transition: border-color 0.15s ease;
  position: relative;
}

.stat-card:hover {
  border-color: var(--accent);
}

.stat-value {
  font-family: 'Archivo Black', sans-serif;
  font-size: 2rem;
  color: var(--accent);
  margin-bottom: 0.4rem;
  line-height: 1;
}

.stat-label {
  font-family: 'Archivo Black', sans-serif;
  text-transform: uppercase;
  letter-spacing: 0.12em;
  font-size: 0.8rem;
  margin-bottom: 0.35rem;
}

.stat-detail {
  font-size: 0.75rem;
  opacity: 0.5;
  line-height: 1.3;
}

/* Tables (shared) */
.compare-table {
  width: 100%;
  border: 1px solid rgba(255,255,255,0.12);
}

.table-header {
  display: grid;
  grid-template-columns: 1.4fr 1fr 1fr 1fr;
  background: rgba(255,255,255,0.06);
  border-bottom: 1px solid rgba(255,255,255,0.12);
}

.th {
  font-family: 'Archivo Black', sans-serif;
  text-transform: uppercase;
  font-size: 0.65rem;
  letter-spacing: 0.12em;
  padding: 0.7rem 0.8rem;
  opacity: 0.6;
}

.table-row {
  display: grid;
  grid-template-columns: 1.4fr 1fr 1fr 1fr;
  border-bottom: 1px solid rgba(255,255,255,0.06);
  transition: background 0.1s ease;
}

.table-row:last-child {
  border-bottom: none;
}

.table-row:hover {
  background: rgba(255,255,255,0.03);
}

.td {
  padding: 0.6rem 0.8rem;
  font-size: 0.8rem;
  display: flex;
  align-items: center;
}

.label-cell {
  font-weight: 600;
  font-size: 0.78rem;
}

.mono-cell {
  font-family: 'JetBrains Mono', monospace;
  font-size: 0.75rem;
  opacity: 0.8;
}

.mono-cell.accent {
  color: var(--accent);
  opacity: 1;
  font-weight: 700;
}

/* Caveat */
.caveat a {
  color: inherit;
}

.caveat {
  text-align: center;
  font-size: 0.8rem;
  opacity: 0.75;
  margin-top: 2rem;
  font-style: italic;
  line-height: 1.6;
}

/* Mobile */
@media (max-width: 768px) {
  .stat-grid {
    grid-template-columns: repeat(2, 1fr);
    gap: 0.75rem;
  }

  .stat-value {
    font-size: 1.5rem;
  }

  .stat-card {
    padding: 1rem;
  }

  .table-header,
  .table-row {
    grid-template-columns: 1.2fr 1fr 1fr 1fr;
  }

  .th {
    font-size: 0.55rem;
    padding: 0.5rem 0.4rem;
  }

  .td {
    font-size: 0.7rem;
    padding: 0.5rem 0.4rem;
  }

  .mono-cell {
    font-size: 0.65rem;
  }

  .label-cell {
    font-size: 0.68rem;
  }

  .perf-tab {
    padding: 0.4rem 0.8rem;
    font-size: 0.7rem;
  }
}

@media (max-width: 480px) {
  .stat-grid {
    grid-template-columns: 1fr 1fr;
  }

  .table-header,
  .table-row,

  .th {
    font-size: 0.5rem;
    padding: 0.4rem 0.3rem;
    letter-spacing: 0.05em;
  }

  .td {
    font-size: 0.6rem;
    padding: 0.4rem 0.3rem;
  }

  .mono-cell {
    font-size: 0.55rem;
  }

  .label-cell {
    font-size: 0.58rem;
  }

}
</style>

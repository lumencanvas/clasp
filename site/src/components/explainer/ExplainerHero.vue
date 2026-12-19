<script setup>
import ClaspLogo from '../ClaspLogo.vue'
</script>

<template>
  <section class="explainer-section hero-section" id="hero">
    <div class="lockup">
      <div class="logo">
        <ClaspLogo color="#fff" />
      </div>
      <h1>CLASP</h1>
      <p class="tagline">Creative Low-Latency Application Streaming Protocol</p>
      <p class="meta">
        One server that connects OSC, MIDI, DMX, Art-Net, MQTT and web apps,<br>
        with live shared state. For shows, installations and interactive spaces.
      </p>
      <div class="hero-actions">
        <a class="hero-btn primary" href="https://docs.clasp.to/getting-started/first-connection">Get started</a>
        <router-link class="hero-btn" to="/playground">Try the playground</router-link>
      </div>
    </div>
      <div class="scroll-hint" aria-hidden="true">
        <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
          <polyline points="6 9 12 15 18 9"/>
        </svg>
      </div>
  </section>
</template>

<style scoped>
.hero-section {
  background: #1a1a1a;
  color: #fff;
  min-height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  position: relative;
}

.lockup {
  animation: fadeUp 1s ease;
}

.lockup h1 {
  color: #fff;
}

.lockup .tagline {
  color: rgba(255,255,255,0.8);
}

.lockup .meta {
  color: rgba(255,255,255,0.6);
}

.hero-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.75rem;
  justify-content: center;
  margin-top: 2rem;
}

.hero-btn {
  border: 2px solid rgba(255,255,255,0.6);
  color: #fff;
  font-size: 0.85rem;
  letter-spacing: 0.06em;
  padding: 0.7rem 1.2rem;
  text-decoration: none;
}

.hero-btn.primary {
  background: #fff;
  border-color: #fff;
  color: #1a1a1a;
}

.hero-btn:hover,
.hero-btn:focus-visible {
  outline: 2px solid #e63946;
  outline-offset: 2px;
}

.scroll-hint {
  position: absolute;
  bottom: 2rem;
  left: 50%;
  animation: bounce 2s ease infinite;
  color: rgba(255,255,255,0.4);
}
</style>

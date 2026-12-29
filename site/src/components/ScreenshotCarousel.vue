<script setup>
import { ref, onMounted, onUnmounted } from 'vue'

const screenshots = [
  {
    src: '/screenshots/patchbay-plant.png',
    alt: 'The CLASP Bridge patchbay: an iPad and a Modbus PLC cabled to Resolume, Art-Net stage lights and a WebSocket dashboard',
    caption: 'Plug in what sends on the left and what receives on the right, then draw cables between them'
  },
  {
    src: '/screenshots/patchbay-cable.png',
    alt: 'A cable selected: a PLC temperature, 18 to 26 C, mapped to a red channel, 0 to 255, with an S-curve feel',
    caption: 'Click a cable to shape it: map the range, pick a feel, smooth or flip it'
  },
  {
    src: '/screenshots/add-device.png',
    alt: 'The Add an input picker: controllers, tablets, lighting desks, sensors, web pages, webhooks, PLCs',
    caption: 'Pick what you have: MIDI controllers, OSC apps, lighting desks, MQTT sensors, PLCs and more'
  },
  {
    src: '/screenshots/industrial.png',
    alt: 'An OPC UA server set up in the Bridge: its writes switch on and eight points browsed from the server',
    caption: 'PLCs and SCADA servers too: browse or paste their tags, and writes stay off until you turn them on'
  },
  {
    src: '/screenshots/studio.png',
    alt: 'The Studio sheet with its rules, access, MQTT and OSC options',
    caption: 'The Studio is a CLASP relay on your computer, with its options a click away'
  },
  {
    src: '/screenshots/rules.png',
    alt: 'The Rules page with four rules written as sentences',
    caption: 'Rules read as sentences and run on the Studio, with no app open'
  },
  {
    src: '/screenshots/access.png',
    alt: 'The Access page with scopes and a write check',
    caption: 'Decide who may read and write what, in the same app config any relay runs'
  },
  {
    src: '/screenshots/route.png',
    alt: 'The New route sheet scaling every iPad fader onto a lighting channel',
    caption: 'Routes match address patterns and reshape values, for what a single cable cannot say'
  },
  {
    src: '/screenshots/monitor.png',
    alt: 'The Monitor listing every message on the Studio',
    caption: 'Watch every message on the Studio as it happens'
  }
]

const currentIndex = ref(0)
let autoplayInterval = null

function next() {
  currentIndex.value = (currentIndex.value + 1) % screenshots.length
}

function prev() {
  currentIndex.value = (currentIndex.value - 1 + screenshots.length) % screenshots.length
}

function goTo(index) {
  currentIndex.value = index
}

function startAutoplay() {
  autoplayInterval = setInterval(next, 5000)
}

function stopAutoplay() {
  if (autoplayInterval) {
    clearInterval(autoplayInterval)
    autoplayInterval = null
  }
}

onMounted(() => {
  startAutoplay()
})

onUnmounted(() => {
  stopAutoplay()
})
</script>

<template>
  <div class="carousel" @mouseenter="stopAutoplay" @mouseleave="startAutoplay">
    <div class="carousel-container">
      <button class="carousel-btn prev" @click="prev" aria-label="Previous screenshot">
        <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
          <polyline points="15 18 9 12 15 6"/>
        </svg>
      </button>

      <div class="carousel-track">
        <div
          v-for="(shot, index) in screenshots"
          :key="shot.src"
          class="carousel-slide"
          :class="{ active: index === currentIndex }"
        >
          <img :src="shot.src" :alt="shot.alt" />
        </div>
      </div>

      <button class="carousel-btn next" @click="next" aria-label="Next screenshot">
        <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
          <polyline points="9 18 15 12 9 6"/>
        </svg>
      </button>
    </div>

    <p class="carousel-caption">{{ screenshots[currentIndex].caption }}</p>

    <div class="carousel-dots">
      <button
        v-for="(shot, index) in screenshots"
        :key="index"
        class="dot"
        :class="{ active: index === currentIndex }"
        @click="goTo(index)"
        :aria-label="`Go to screenshot ${index + 1}`"
      />
    </div>
  </div>
</template>

<style scoped>
.carousel {
  max-width: 900px;
  margin: 0 auto 3rem;
}

.carousel-container {
  position: relative;
  display: flex;
  align-items: center;
  gap: 1rem;
}

.carousel-track {
  position: relative;
  flex: 1;
  aspect-ratio: 4/3;
  overflow: hidden;
  border: 2px solid var(--border);
  background: var(--bg-darker);
}

.carousel-slide {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  opacity: 0;
  transition: opacity 0.4s ease;
}

.carousel-slide.active {
  opacity: 1;
}

.carousel-slide img {
  width: 100%;
  height: 100%;
  object-fit: contain;
  background: #1a1a1a;
}

.carousel-btn {
  flex-shrink: 0;
  width: 48px;
  height: 48px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--bg-card);
  border: 2px solid var(--border);
  color: var(--text);
  cursor: pointer;
  transition: all 0.2s;
}

.carousel-btn:hover {
  background: var(--accent);
  border-color: var(--accent);
  color: white;
}

.carousel-caption {
  text-align: center;
  color: var(--text-muted);
  margin-top: 1rem;
  font-size: 0.9rem;
  min-height: 1.5em;
}

.carousel-dots {
  display: flex;
  justify-content: center;
  gap: 0.5rem;
  margin-top: 1rem;
}

.dot {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: var(--border);
  border: none;
  cursor: pointer;
  transition: all 0.2s;
}

.dot:hover {
  background: var(--text-muted);
}

.dot.active {
  background: var(--accent);
  transform: scale(1.2);
}

@media (max-width: 768px) {
  .carousel-btn {
    width: 36px;
    height: 36px;
  }

  .carousel-btn svg {
    width: 18px;
    height: 18px;
  }
}
</style>

<script setup lang="ts">
// Square-capped line icons drawn for the console, 18 px.
defineProps<{ name: string }>()

const paths: Record<string, string> = {
  overview: 'M3 3h6v8H3zM11 3h6v4h-6zM11 9h6v8h-6zM3 13h6v4H3z',
  clients: 'M3 4h14v9H3zM7 16h6M10 13v3',
  tree: 'M4 3v14M4 6h5M4 11h5M4 16h5M11 4h6v4h-6zM11 9h6v4h-6zM11 14h6v3h-6z',
  tap: 'M2 10h3l2-6 3 12 3-9 2 3h3',
  settings: 'M3 5h14M3 10h14M3 15h14M7 3v4M13 8v4M9 13v4',
  people: 'M7 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM2 17c0-3 2-5 5-5s5 2 5 5M13 4a3 3 0 0 1 0 5M15 12c2 .6 3 2.4 3 5',
  sun: 'M10 6a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM10 1v2M10 17v2M1 10h2M17 10h2M3.6 3.6l1.4 1.4M15 15l1.4 1.4M3.6 16.4 5 15M15 5l1.4-1.4',
  moon: 'M16 12.5A7 7 0 0 1 7.5 4 7 7 0 1 0 16 12.5z',
  check: 'M3 10l4 4 10-10',
  alert: 'M10 2 1 18h18zM10 8v4M10 14v2',
  pause: 'M6 4v12M14 4v12',
  play: 'M5 3l12 7-12 7z',
  plug: 'M7 2v4M13 2v4M5 6h10v4a5 5 0 0 1-10 0zM10 15v3',
  door: 'M5 18V3h10v15M3 18h14M12 10v1',
  history: 'M3 10a7 7 0 1 0 2-4.9M3 3v3h3M10 6v4l3 2',
  cluster: 'M3 3h5v5H3zM12 3h5v5h-5zM7.5 12h5v5h-5zM8 5.5h4M5.5 8l3 4M14.5 8l-3 4',
  globe: 'M10 3a7 7 0 1 0 0 14a7 7 0 1 0 0-14M3 10h14M10 3c-3 3.5-3 10.5 0 14M10 3c3 3.5 3 10.5 0 14',
  search: 'M8.5 3a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11zM12.5 12.5 17 17',
  copy: 'M7 7h10v10H7zM3 13V3h10',
  key: 'M7 13a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM10 10h8M15 10v3M18 10v2',
  shield: 'M10 2l7 3v5c0 4-3 7-7 8-4-1-7-4-7-8V5zM7 10l2 2 4-4',
  flow: 'M3 5h5v4H3zM12 11h5v4h-5zM8 7h2a2 2 0 0 1 2 2v4',
  bridge: 'M2 14h16M4 14v-3a6 6 0 0 1 12 0v3M7 14V9M13 14V9M10 14V7',
  gauge: 'M3 14a7 7 0 1 1 14 0M10 14l3-5M3 17h14',
}
</script>

<template>
  <svg width="18" height="18" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="square" aria-hidden="true">
    <path :d="paths[name] ?? ''" />
  </svg>
</template>

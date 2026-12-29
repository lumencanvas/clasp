<script setup lang="ts">
// The CLASP mark: two brackets holding three lines, with the node at the
// centre. Drawn in the page's ink so it follows light and dark.
withDefaults(defineProps<{ size?: number }>(), { size: 34 })
</script>

<template>
  <svg :width="size" :height="size" viewBox="0 0 300 300" role="img" aria-label="CLASP">
    <path d="M35 150V60Q35 25 70 25H120V55H85Q65 55 65 75V225Q65 245 85 245H120V275H70Q35 275 35 240Z" fill="var(--ink)" />
    <path d="M265 150V60Q265 25 230 25H180V55H215Q235 55 235 75V225Q235 245 215 245H180V275H230Q265 275 265 240Z" fill="var(--ink)" />
    <g stroke="var(--ink)" stroke-width="7" stroke-linecap="round">
      <line x1="65" y1="110" x2="235" y2="110" />
      <line x1="65" y1="150" x2="235" y2="150" />
      <line x1="65" y1="190" x2="235" y2="190" />
    </g>
    <circle cx="150" cy="150" r="28" fill="var(--card)" stroke="var(--ink)" stroke-width="8" />
    <circle cx="150" cy="150" r="11" fill="#FF5F1F" />
  </svg>
</template>

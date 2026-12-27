<script setup lang="ts">
import { computed } from 'vue'
import { CATEGORIES, type Category } from '../../lib/catalog'
import type { Side } from '../../lib/patch-model'
import { useDiagnostics } from '../../composables/useDiagnostics'
import { RECIPES, type Recipe } from '../../lib/recipes'
import PIcon from './PIcon.vue'
import Sheet from './Sheet.vue'

const props = defineProps<{ side: Side }>()
const emit = defineEmits<{ choose: [category: Category]; recipe: [recipe: Recipe]; close: [] }>()

const { protocolAvailable } = useDiagnostics()

const list = computed(() => CATEGORIES.filter((c) => c.side === props.side))
const recipes = computed(() => RECIPES.filter((r) => r.side === props.side))

function why(c: Category): string | null {
  if (c.later) return c.later
  if (c.protocol && !protocolAvailable(c.protocol)) return 'This build of the Bridge does not include it.'
  if (c.kinds && !c.kinds.some((k) => protocolAvailable(k.protocol))) return 'This build of the Bridge does not include it.'
  return null
}
</script>

<template>
  <Sheet
    :title="side === 'in' ? 'Add an input' : 'Add an output'"
    :subtitle="side === 'in' ? 'Pick what sends: you can plug in more than one.' : 'Pick what should be controlled.'"
    wide
    @close="emit('close')"
  >
    <div class="grid">
      <button
        v-for="c in list"
        :key="c.id"
        class="choice"
        :disabled="!!why(c)"
        :title="why(c) ?? ''"
        @click="emit('choose', c)"
      >
        <span class="ico"><PIcon :name="c.icon" :size="20" /></span>
        <span class="text">
          <b>{{ c.title }}</b>
          <span>{{ c.blurb }}</span>
          <small v-if="c.later" class="later">{{ c.later }}</small>
          <code>{{ why(c) ? (c.later ? 'planned' : 'not in this build') : c.tech }}</code>
        </span>
      </button>
    </div>
    <template v-if="recipes.length">
      <p class="or"><span>or start from a recipe</span></p>
      <div class="recipes">
        <button v-for="r in recipes" :key="r.id" class="recipe" @click="emit('recipe', r)">
          <b>{{ r.from }}</b>
          <span class="arrow">&rarr;</span>
          <b>{{ r.to }}</b>
          <span class="blurb">{{ r.blurb }}</span>
        </button>
      </div>
    </template>
  </Sheet>
</template>

<style scoped>
.grid { display: grid; grid-template-columns: 1fr 1fr; gap: var(--sp3); }
.choice {
  display: flex;
  gap: var(--sp3);
  padding: var(--sp4);
  border: 1.5px solid var(--rule);
  border-radius: var(--r-card);
  background: var(--leaf);
  box-shadow: var(--block);
  color: var(--ink);
  text-align: left;
  cursor: pointer;
  transition: transform .08s, border-color .12s;
}
.choice:hover:not(:disabled) { border-color: var(--verdigris); }
.choice:active:not(:disabled) { transform: translateY(2px); box-shadow: var(--block-lo); }
.choice:disabled { opacity: .55; cursor: default; box-shadow: none; background: var(--paper-worn); }
.ico {
  display: grid; place-items: center;
  width: 40px; height: 40px; flex: none;
  border-radius: var(--r-ctl);
  background: var(--verdigris-wash); color: var(--verdigris);
}
.text { display: flex; flex-direction: column; gap: 3px; }
.text b { font: 700 15px/1.2 var(--font-body); }
.text span { color: var(--graphite); font: 500 13px/1.35 var(--font-body); }
.text .later { color: var(--ink); font: 600 12px/1.35 var(--font-body); }
.text code { color: var(--pencil); font: 500 11px/1.3 var(--font-code); margin-top: 2px; }
.or { display: flex; align-items: center; gap: var(--sp3); margin: var(--sp5) 0 var(--sp3); color: var(--pencil); font: 600 13px/1 var(--font-body); }
.or::before, .or::after { content: ''; flex: 1; height: 1.5px; background: var(--rule); }
.recipes { display: flex; flex-direction: column; gap: var(--sp2); }
.recipe {
  display: flex; align-items: center; gap: var(--sp2);
  padding: var(--sp3) var(--sp4);
  border: 1.5px solid var(--rule); border-radius: var(--r-ctl);
  background: var(--leaf); color: var(--ink); cursor: pointer;
  font: 700 14px/1.2 var(--font-body); text-align: left;
}
.recipe:hover { border-color: var(--verdigris); }
.arrow { color: var(--verdigris); }
.blurb { margin-left: auto; color: var(--pencil); font: 500 13px/1.2 var(--font-body); }
</style>

import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import { fileURLToPath } from 'node:url'

// The build goes into the crate that embeds it. `npm run dev` serves the
// UI on 5173 and sends /api to a console on 7380, so run a relay with
// --console alongside.
const target = process.env.CLASP_CONSOLE ?? 'http://127.0.0.1:7380'

export default defineConfig({
  plugins: [vue()],
  base: '/',
  build: {
    outDir: fileURLToPath(new URL('../../crates/clasp-console-assets/dist', import.meta.url)),
    emptyOutDir: true,
    assetsInlineLimit: 0,
    sourcemap: false,
  },
  server: {
    port: 5173,
    proxy: {
      '/api': { target, changeOrigin: true, ws: true },
    },
  },
})

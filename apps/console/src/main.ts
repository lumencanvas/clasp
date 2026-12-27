import { createApp } from 'vue'
import '@fontsource/archivo/latin-400.css'
import '@fontsource/archivo/latin-600.css'
import '@fontsource/archivo/latin-700.css'
import '@fontsource/archivo-black/latin-400.css'
import '@fontsource/jetbrains-mono/latin-400.css'
import '@fontsource/jetbrains-mono/latin-600.css'
import './styles.css'
import App from './App.vue'
import { router } from './router'

// A relay restarted on a new version serves pages under new names: an
// open page that asks for an old one loads the new version instead.
// At most once in 30 s, so a page that is really missing does not loop.
window.addEventListener('vite:preloadError', (event) => {
  const last = Number(sessionStorage.getItem('clasp-reloaded') ?? 0)
  if (Date.now() - last < 30_000) return
  event.preventDefault()
  sessionStorage.setItem('clasp-reloaded', String(Date.now()))
  window.location.reload()
})

createApp(App).use(router).mount('#app')

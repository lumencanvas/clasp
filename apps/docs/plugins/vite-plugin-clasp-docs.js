import fs from 'fs'
import path from 'path'
import { fileURLToPath } from 'url'
import matter from 'gray-matter'
import MarkdownIt from 'markdown-it'
import hljs from 'highlight.js'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const DOCS_DIR = path.resolve(__dirname, '../../../docs')

const IMAGES_DIR = path.join(DOCS_DIR, 'images')
const IMAGE_TYPES = { '.webp': 'image/webp', '.png': 'image/png', '.jpg': 'image/jpeg', '.svg': 'image/svg+xml' }

function walkFiles(dir) {
  if (!fs.existsSync(dir)) return []
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name)
    return entry.isDirectory() ? walkFiles(full) : [full]
  })
}

const VIRTUAL_MANIFEST = 'virtual:docs-manifest'
const VIRTUAL_CONTENT = 'virtual:docs-content'
const RESOLVED_MANIFEST = '\0' + VIRTUAL_MANIFEST
const RESOLVED_CONTENT = '\0' + VIRTUAL_CONTENT

// The same ids GitHub gives headings, so an anchor works in both places:
// punctuation goes, each space becomes a hyphen.
function slugify(text) {
  return text
    .trim()
    .toLowerCase()
    .replace(/[^\w\s-]/g, '')
    .replace(/\s/g, '-')
}

function walkDir(dir, base = '') {
  if (!fs.existsSync(dir)) return []
  const entries = fs.readdirSync(dir, { withFileTypes: true })
  let files = []
  for (const entry of entries) {
    const rel = base ? `${base}/${entry.name}` : entry.name
    if (entry.isDirectory()) {
      files = files.concat(walkDir(path.join(dir, entry.name), rel))
    } else if (entry.name.endsWith('.md')) {
      files.push(rel)
    }
  }
  return files
}

function extractHeadings(content) {
  const headings = []
  const regex = /^(#{1,6})\s+(.+)$/gm
  let match
  while ((match = regex.exec(content))) {
    const level = match[1].length
    const text = match[2]
      .replace(/\*\*(.+?)\*\*/g, '$1')
      .replace(/\*(.+?)\*/g, '$1')
      .replace(/`(.+?)`/g, '$1')
      .replace(/\[(.+?)\]\(.+?\)/g, '$1')
      .trim()
    headings.push({ level, text, id: slugify(text) })
  }
  return headings
}

function extractTitle(content) {
  const match = content.match(/^#\s+(.+)$/m)
  if (!match) return null
  return match[1]
    .replace(/\*\*(.+?)\*\*/g, '$1')
    .replace(/\*(.+?)\*/g, '$1')
    .replace(/`(.+?)`/g, '$1')
    .replace(/\[(.+?)\]\(.+?\)/g, '$1')
    .trim()
}

function processCallouts(html) {
  // Transform GitHub-style alerts: > [!NOTE], > [!TIP], > [!WARNING], > [!IMPORTANT], > [!CAUTION]
  return html.replace(
    /<blockquote>\s*<p>\[!(NOTE|TIP|WARNING|IMPORTANT|CAUTION)\]\s*/gi,
    (_, type) => {
      const t = type.toLowerCase()
      const label = t.charAt(0).toUpperCase() + t.slice(1)
      return `<blockquote class="callout callout-${t}"><p><span class="callout-title">${label}</span> `
    }
  )
}

function createMarkdownRenderer() {
  const md = new MarkdownIt({
    html: true,
    linkify: true,
    typographer: true,
    highlight(str, lang) {
      if (lang && hljs.getLanguage(lang)) {
        try {
          return `<pre class="hljs"><code class="language-${lang}">${hljs.highlight(str, { language: lang }).value}</code></pre>`
        } catch (_) { /* fall through */ }
      }
      return `<pre class="hljs"><code>${md.utils.escapeHtml(str)}</code></pre>`
    }
  })

  // Transform .md links to site routes
  const defaultLinkOpen = md.renderer.rules.link_open || function (tokens, idx, options, _env, self) {
    return self.renderToken(tokens, idx, options)
  }

  // A picture beside the docs (docs/images/...) is served from the same
  // path under the site root, so a relative src works here and on GitHub.
  const defaultImage = md.renderer.rules.image
  md.renderer.rules.image = function (tokens, idx, options, env, self) {
    const token = tokens[idx]
    const src = token.attrGet('src')
    if (src && !/^(https?:|data:|\/)/.test(src)) {
      const currentDir = path.posix.dirname(env.filePath || '')
      token.attrSet('src', '/' + path.posix.normalize(path.posix.join(currentDir, src)))
    }
    token.attrSet('loading', 'lazy')
    return defaultImage(tokens, idx, options, env, self)
  }

  md.renderer.rules.link_open = function (tokens, idx, options, env, self) {
    const hrefIdx = tokens[idx].attrIndex('href')
    if (hrefIdx >= 0) {
      let href = tokens[idx].attrs[hrefIdx][1]
      if (!/^(https?:|mailto:|#)/.test(href)) {
        const [linkPath, anchor] = href.split('#')
        if (linkPath.endsWith('.md') || (linkPath.includes('/') && !linkPath.startsWith('/'))) {
          let resolved = linkPath.replace(/\.md$/, '')
          // Resolve any relative path (including bare filenames) against the current file's directory
          if (!resolved.startsWith('/')) {
            const currentDir = path.posix.dirname(env.filePath || env.docPath || '')
            resolved = path.posix.normalize(path.posix.join(currentDir, resolved))
          }
          if (!resolved.startsWith('/')) resolved = '/' + resolved
          // A README is its folder's page; a bare README.md is this folder's.
          resolved = resolved.replace(/\/README$/, '') || '/'
          resolved = resolved.replace(/\/+/g, '/')
          if (anchor) resolved += '#' + anchor
          tokens[idx].attrs[hrefIdx][1] = resolved
        }
      }
    }
    return defaultLinkOpen(tokens, idx, options, env, self)
  }

  // Add id attributes to headings
  md.renderer.rules.heading_open = function (tokens, idx) {
    const inline = tokens[idx + 1]
    const text = inline?.children?.map(t => t.content).join('') || ''
    const id = slugify(text)
    return `<${tokens[idx].tag} id="${id}">`
  }

  return md
}

export default function claspDocs() {
  const md = createMarkdownRenderer()
  let cache = null

  function scanDocs() {
    if (!fs.existsSync(DOCS_DIR)) {
      console.warn('[clasp-docs] docs directory not found:', DOCS_DIR)
      return {}
    }

    const files = walkDir(DOCS_DIR)
    const result = {}

    for (const file of files) {
      const fullPath = path.join(DOCS_DIR, file)
      const raw = fs.readFileSync(fullPath, 'utf-8')
      const { data: frontmatter, content } = matter(raw)

      let docPath = file.replace(/\.md$/, '')
      if (docPath.endsWith('/README') || docPath === 'README') {
        docPath = docPath.replace(/\/?README$/, '') || 'index'
      }
      if (docPath === 'index' && file !== 'index.md' && !file.endsWith('/README.md')) {
        // Don't override index for non-root README files
      }

      const headings = extractHeadings(content)
      const title = frontmatter.title || extractTitle(content) || formatPathAsTitle(docPath)
      const section = frontmatter.section || docPath.split('/')[0] || 'root'
      const rawHtml = md.render(content, { docPath, filePath: file })
      const withCallouts = processCallouts(rawHtml)
      // Wrap tables for mobile horizontal scrolling
      const html = withCallouts.replace(
        /<table>/g,
        '<div class="table-wrap"><table>'
      ).replace(
        /<\/table>/g,
        '</table></div>'
      )

      result[docPath] = {
        path: docPath,
        file,
        title,
        section,
        order: frontmatter.order ?? 999,
        description: frontmatter.description || '',
        headings,
        html
      }
    }

    return result
  }

  function formatPathAsTitle(docPath) {
    const last = docPath.split('/').pop()
    return last
      .replace(/-/g, ' ')
      .replace(/\b\w/g, c => c.toUpperCase())
  }

  return {
    name: 'vite-plugin-clasp-docs',

    resolveId(id) {
      if (id === VIRTUAL_MANIFEST) return RESOLVED_MANIFEST
      if (id === VIRTUAL_CONTENT) return RESOLVED_CONTENT
    },

    load(id) {
      if (id === RESOLVED_MANIFEST || id === RESOLVED_CONTENT) {
        if (!cache) cache = scanDocs()
      }

      if (id === RESOLVED_MANIFEST) {
        const manifest = Object.values(cache).map(({ html, ...meta }) => meta)
        return `export default ${JSON.stringify(manifest)}`
      }

      if (id === RESOLVED_CONTENT) {
        return `export default ${JSON.stringify(cache)}`
      }
    },

    buildStart() {
      if (!cache) cache = scanDocs()

      const allPaths = new Set(Object.keys(cache))
      const warnings = []
      let missingFrontmatter = 0

      for (const doc of Object.values(cache)) {
        // Check for missing frontmatter title
        if (!doc.description) {
          missingFrontmatter++
        }

        // Every picture a page shows must be there.
        for (const img of doc.html.matchAll(/<img src="\/([^"]+)"/g)) {
          if (!fs.existsSync(path.join(DOCS_DIR, img[1]))) {
            warnings.push(`[${doc.file}] missing image: /${img[1]}`)
          }
        }

        // Extract internal links from HTML and validate
        const linkRegex = /href="(\/[^"#]*)/g
        let match
        while ((match = linkRegex.exec(doc.html))) {
          let linkPath = match[1].replace(/^\//, '').replace(/\/$/, '')
          if (!linkPath) continue
          // Check: exact path, directory index, or section prefix (any child page exists)
          const isValid = allPaths.has(linkPath) ||
            allPaths.has(linkPath + '/index') ||
            [...allPaths].some(p => p.startsWith(linkPath + '/'))
          if (!isValid) {
            warnings.push(`[${doc.file}] broken link: /${linkPath}`)
          }
        }
      }

      if (warnings.length > 0) {
        console.warn(`\n[clasp-docs] ${warnings.length} broken link(s):`)
        warnings.forEach(w => console.warn(`  ${w}`))
      }
      if (missingFrontmatter > 0) {
        console.warn(`[clasp-docs] ${missingFrontmatter}/${Object.keys(cache).length} docs missing description frontmatter`)
      }
      if (warnings.length === 0 && missingFrontmatter === 0) {
        console.log(`[clasp-docs] ${Object.keys(cache).length} docs validated, 0 issues`)
      }
      console.log('')
    },

    configureServer(server) {
      // The pictures under docs/images, at /images/...
      server.middlewares.use((req, res, next) => {
        const url = decodeURIComponent((req.url || '').split('?')[0])
        if (!url.startsWith('/images/')) return next()
        const file = path.join(DOCS_DIR, url)
        if (!file.startsWith(IMAGES_DIR + path.sep) || !fs.existsSync(file)) return next()
        res.setHeader('Content-Type', IMAGE_TYPES[path.extname(file)] || 'application/octet-stream')
        fs.createReadStream(file).pipe(res)
      })
      server.watcher.add(DOCS_DIR)
      server.watcher.on('change', (file) => {
        if (file.startsWith(DOCS_DIR) && file.endsWith('.md')) {
          cache = null
          const manifestMod = server.moduleGraph.getModuleById(RESOLVED_MANIFEST)
          if (manifestMod) server.moduleGraph.invalidateModule(manifestMod)
          const contentMod = server.moduleGraph.getModuleById(RESOLVED_CONTENT)
          if (contentMod) server.moduleGraph.invalidateModule(contentMod)
          server.ws.send({ type: 'full-reload' })
        }
      })
    },

    generateBundle() {
      if (!cache) cache = scanDocs()

      for (const file of walkFiles(IMAGES_DIR)) {
        this.emitFile({
          type: 'asset',
          fileName: path.posix.join('images', path.relative(IMAGES_DIR, file).split(path.sep).join('/')),
          source: fs.readFileSync(file)
        })
      }

      const baseUrl = 'https://docs.clasp.to'
      const today = new Date().toISOString().split('T')[0]
      const urls = Object.values(cache).map(doc => {
        const loc = doc.path === 'index' ? '/' : '/' + doc.path
        return `  <url><loc>${baseUrl}${loc}</loc><lastmod>${today}</lastmod></url>`
      })

      const sitemap = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
        `  <url><loc>${baseUrl}/</loc><lastmod>${today}</lastmod><priority>1.0</priority></url>`,
        ...urls,
        '</urlset>'
      ].join('\n')

      this.emitFile({
        type: 'asset',
        fileName: 'sitemap.xml',
        source: sitemap
      })
    }
  }
}

import { defineConfig } from 'vitepress'
import { renderMermaidSVG } from 'beautiful-mermaid'

// The guides under `docs/`, grouped by what the reader is doing. Each file has a page in `pages/`
// that includes it; `team-simulators.md` is the home page.
const groups = [
  ['Set up', [
    ['fleet-hub.md', 'Run the hub'],
    ['fleet-macs.md', 'Add and watch Macs'],
    ['fleet-people.md', 'Add people'],
    ['fleet-proxy.md', 'Reverse proxies'],
  ]],
  ['Use', [
    ['fleet-builds.md', 'Builds and reviews'],
    ['fleet-sessions.md', 'Use a device in the browser'],
    ['simulator-network.md', 'Offline simulator tests'],
    ['fleet-runs.md', 'Flow runs and reports'],
  ]],
  ['Automate', [
    ['fleet-agents.md', 'Connect agents and CI'],
    ['fleet-device-control.md', 'Device control'],
    ['fleet-disposable-workers.md', 'Disposable workers'],
    ['fleet-cli.md', 'Fleet CLI'],
    ['flows.md', 'Test flows'],
    ['run-videos.md', 'Run videos'],
    ['review-hooks.md', 'Review webhooks'],
  ]],
  ['Operate', [
    ['fleet-operations.md', 'Operate a fleet'],
    ['fleet-troubleshooting.md', 'Troubleshooting'],
  ]],
  ['Reference', [
    ['fleet.md', 'How a fleet works'],
    ['fleet-configuration.md', 'Configuration reference'],
    ['fleet-security.md', 'Security'],
    ['remote.md', 'Remote control'],
  ]],
  ['Architecture', [
    ['fleet-architecture.md', 'Engineering handbook'],
    ['fleet-architecture-c4.md', 'C4 architecture views'],
    ['fleet-architecture-runtime.md', 'Device Router and runtime'],
    ['fleet-architecture-data.md', 'Data model and persistence'],
    ['fleet-architecture-operations.md', 'Deployment and capacity'],
    ['fleet-architecture-decisions.md', 'Decision records'],
  ]],
]
const guides = [['team-simulators.md', 'Get started'], ...groups.flatMap(([, items]) => items)]
const pages = new Set(guides.map(([file]) => file))
const repository = 'https://github.com/ldakhoa/tether'
const source = repository + '/blob/main/'
const docs = source + 'docs/'

export default defineConfig({
  title: 'Tether Fleet',
  description: 'Share simulators, test builds, and review results with your team.',
  base: '/fleet/docs/',
  srcDir: 'pages',
  cleanUrls: true,
  sitemap: { hostname: 'https://tethercli.space/fleet/docs/' },
  markdown: {
    anchor: { slugify: title => title.toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, '').trim().replace(/\s+/g, '-') },
    config(markdown) {
      const fence = markdown.renderer.rules.fence
      markdown.renderer.rules.fence = (tokens, index, ...args) => {
        const token = tokens[index]
        if (token.info.trim() !== 'mermaid') return fence(tokens, index, ...args)

        // The SVG renderer expects space-separated keys on composite ER attributes.
        const diagram = token.content.replaceAll('PK,FK', 'PK FK')
        const svg = renderMermaidSVG(diagram, { font: 'system-ui' })
          .replace(/@import url\([^)]+\);/g, '') // Use system fonts without external requests.
        const image = Buffer.from(svg).toString('base64')
        const heading = tokens.slice(0, index).findLastIndex(t => t.type === 'heading_open')
        const title = heading < 0 ? 'Diagram' : markdown.utils.escapeHtml(tokens[heading + 1].content)
        return `<figure>
          <FleetDiagram label="${title}" src="data:image/svg+xml;base64,${image}" />
          <details><summary>Diagram source</summary><pre>${markdown.utils.escapeHtml(token.content)}</pre></details>
        </figure>`
      }

      const normalize = markdown.normalizeLink
      markdown.normalizeLink = href => {
        // Handbook references to other published guides should stay on the docs site.
        if (href.startsWith(docs) && pages.has(href.slice(docs.length).split('#')[0])) {
          href = href.slice(docs.length)
        }
        const file = href.split('#')[0]
        if (file === 'team-simulators.md') return normalize(href.replace(file, 'index.md'))
        if (file.startsWith('../')) return normalize(source + href.slice(3))
        if (/^[\w-]+\.md$/.test(file) && !pages.has(file)) return normalize(source + 'docs/' + href)
        return normalize(href)
      }
    },
  },
  themeConfig: {
    nav: [{ text: 'Fleet', link: 'https://tethercli.space/fleet/' }],
    socialLinks: [{ icon: 'github', link: repository, ariaLabel: 'Tether Fleet on GitHub' }],
    search: { provider: 'local' },
    outline: [2, 3],
    sidebar: [
      { text: 'Get started', items: [
        { text: 'Overview', link: '/' },
        { text: 'Join your team', link: '/#join-your-team' },
        { text: 'Test a build', link: '/#test-a-build' },
        { text: 'Set up a fleet', link: '/#set-up-a-fleet' },
        { text: 'Upload a build', link: '/#upload-a-build' },
        { text: 'Troubleshooting', link: '/#troubleshoot-the-first-session' },
      ] },
      ...groups.map(([text, items]) => ({
        text,
        items: items.map(([file, label]) => ({ text: label, link: '/' + file.slice(0, -3) })),
      })),
    ],
  },
})

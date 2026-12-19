import { defineConfig } from 'vitepress'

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
]
const guides = [['team-simulators.md', 'Get started'], ...groups.flatMap(([, items]) => items)]
const pages = new Set(guides.map(([file]) => file))
const source = 'https://github.com/ldakhoa/tether/blob/main/'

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
      const normalize = markdown.normalizeLink
      markdown.normalizeLink = href => {
        const file = href.split('#')[0]
        if (file === 'team-simulators.md') return normalize(href.replace(file, 'index.md'))
        if (file.startsWith('../')) return normalize(source + href.slice(3))
        if (/^[\w-]+\.md$/.test(file) && !pages.has(file)) return normalize(source + 'docs/' + href)
        return normalize(href)
      }
    },
  },
  themeConfig: {
    nav: [{ text: 'Tether', link: 'https://tethercli.space/' }],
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

import { defineConfig } from 'vitepress'
import { renderMermaidSVG } from 'beautiful-mermaid'

// The guides under `docs/`, grouped by what the reader is doing. Each file has a page in `pages/`
// that includes it; `team-simulators.md` is the home page. The last text of each entry is the
// description search engines show under the page's title: at most 155 characters.
const groups = [
  ['Set up', [
    ['fleet-lend-and-borrow.md', 'Lend and borrow devices',
      'Lend the iOS simulators and Android emulators on a Mac, borrow one by name from a script or coding agent, and return it when done.'],
    ['fleet-hub.md', 'Run the hub',
      'Start, configure and secure the hub of a self-hosted device farm, on a Mac or in a Linux container.'],
    ['fleet-macs.md', 'Add and watch Macs',
      'Connect Macs to a Tether Fleet hub, share their simulators, emulators and real devices, and watch the load on each Mac.'],
    ['fleet-people.md', 'Add people',
      'Invite people to a Tether Fleet hub with their own accounts or a shared invitation, and choose what each role can do.'],
    ['fleet-access.md', 'HTTPS',
      'Serve a Tether Fleet hub over HTTPS: import or renew a certificate, use a private network, or reach the hub through an SSH tunnel.'],
    ['fleet-proxy.md', 'Reverse proxies',
      'Run a Tether Fleet hub behind a reverse proxy and trust its forwarded addresses, so sign-in limits apply to each person.'],
  ]],
  ['Use', [
    ['fleet-builds.md', 'Builds and reviews',
      'Upload iOS and Android builds to your fleet, test them on simulators and emulators in the browser, and review the results.'],
    ['fleet-sessions.md', 'Use a device in the browser',
      'Open an iOS simulator or Android emulator from your browser, book a device, and see who is using each one.'],
    ['simulator-network.md', 'Offline simulator tests',
      'Test how an app behaves offline: block new network connections on one iOS simulator without disconnecting the Mac.'],
    ['fleet-runs.md', 'Flow runs and reports',
      'Read reports from automated iOS and Android test runs, find the step that failed, and start runs from an agent or the CLI.'],
  ]],
  ['Automate', [
    ['fleet-agents.md', 'Connect agents and CI',
      'Give Claude Code, Codex, Cursor and CI jobs an iOS simulator or Android emulator on your own Macs, step by step.'],
    ['fleet-cloud-ios.md', 'Use your Mac from a cloud agent',
      'Build an exact Git revision on your Mac, check it on one disposable iPhone simulator and watch from a signed-in browser.'],
    ['fleet-device-control.md', 'Device control',
      'Let AI agents and CI jobs control virtual iOS and Android devices on your Macs, and limit which tokens may.'],
    ['fleet-files-and-ports.md', 'Files, ports and adb',
      'Copy files to an iOS simulator or Android emulator you hold in a fleet, reach a development server from it, and use adb.'],
    ['fleet-lab-phones.md', 'Lab phones',
      'Lend real iPhones, iPads and Android phones on your own Mac to AI agents and CI jobs, and clean each phone after use.'],
    ['fleet-gateway.md', 'Other automation tools',
      'Let a device automation tool with its own remote protocol use the iOS simulators and Android emulators of a Tether Fleet.'],
    ['fleet-admission.md', 'Admission rules',
      'Decide who gets a device next: run your own program for each claim to a shared simulator or emulator, or set simple limits.'],
    ['fleet-disposable-workers.md', 'Disposable workers',
      'Give each test a fresh iOS simulator or Android emulator that is deleted after use, on a Mac or, for Android, on Linux.'],
    ['fleet-cli.md', 'Fleet CLI',
      'Use the tether-fleet command on Linux or macOS to upload builds, run tests and control shared simulators without Xcode.'],
    ['flows.md', 'Test flows',
      'Write iOS and Android UI tests as YAML flows, check them locally, and run them on a simulator, an emulator or a fleet.'],
    ['run-videos.md', 'Run videos',
      'Attach a screen recording to each flow in a Tether Fleet test report, and know who can watch it.'],
    ['review-hooks.md', 'Review webhooks',
      'Send a webhook when a build review in Tether Fleet changes to Done or Rejected.'],
  ]],
  ['Operate', [
    ['fleet-operations.md', 'Operate a fleet',
      'Keep a self-hosted device farm running: services on the hub and its Macs, HTTPS, backups, upgrades and removal.'],
    ['fleet-alerts.md', 'Alerts',
      'Tell a Slack channel or a webhook when a Mac in your fleet goes offline, a cleanup fails or a booking waits too long.'],
    ['fleet-troubleshooting.md', 'Troubleshooting',
      'Fix a Tether Fleet hub that does not start, a Mac that does not connect, or a simulator that is busy or shows no picture.'],
  ]],
  ['Reference', [
    ['fleet.md', 'How a fleet works',
      'How Tether Fleet works: one web address for your team, with iOS simulators and Android emulators on many Macs behind it.'],
    ['fleet-configuration.md', 'Configuration reference',
      'Every option, variable and fixed limit of the Tether Fleet hub, its Macs and the tether-fleet command, with the defaults.'],
    ['fleet-api.md', 'HTTP API',
      'Every route of a Tether Fleet hub that a script can call, with who may call it, its fields, its replies and its errors.'],
    ['fleet-device-protocol.md', 'Device protocol',
      'The WebSocket protocol for driving a device booked on a Tether Fleet hub, for writing a client in any language.'],
    ['fleet-lease-channel.md', 'Lease channel',
      'The second connection of a held device in Tether Fleet: its streams for files, ports, commands and adb, with a Node.js example.'],
    ['fleet-security.md', 'Security',
      'What a Tether Fleet trusts, how long credentials last, what the hub can see and store, and how sessions are kept apart.'],
    ['remote.md', 'Remote control',
      'Mirror and control iPhones, iOS simulators and Android devices on your Mac from any browser, with nothing to install there.'],
  ]],
  ['Architecture', [
    ['fleet-architecture.md', 'Engineering handbook',
      'How Tether Fleet is built: the hub, the Macs that run the devices, and the runners that carry out tests.'],
    ['fleet-architecture-c4.md', 'C4 architecture views',
      'Tether Fleet in four C4 diagrams, from the system context down to the code.'],
    ['fleet-architecture-runtime.md', 'Device Router and runtime',
      'Sequence and state diagrams of Tether Fleet: how Macs join, devices are assigned, and sessions reconnect.'],
    ['fleet-architecture-data.md', 'Data model and persistence',
      'The data model of the Tether Fleet hub: its database tables, its files, and which record to trust for each question.'],
    ['fleet-architecture-operations.md', 'Deployment and capacity',
      'Choose a topology for Tether Fleet and size it: one hub, its state, and as many Macs as your team needs.'],
    ['fleet-architecture-decisions.md', 'Decision records',
      'The decisions behind Tether Fleet, such as one active hub and outbound connections from Macs, and when to revisit them.'],
  ]],
]
const guides = [
  ['team-simulators.md', 'Get started',
    'Set up a self-hosted device farm on your own Macs. Your team tests builds on iOS simulators and Android emulators in a browser.'],
  ...groups.flatMap(([, items]) => items),
]
const pages = new Set(guides.map(([file]) => file))
const descriptions = new Map(guides.map(([file, , description]) => [file, description]))
const source = 'https://github.com/ldakhoa/tether/blob/main/'
const docs = source + 'docs/'

export default defineConfig({
  title: 'Tether Fleet',
  description: 'Share simulators, test builds, and review results with your team.',
  base: '/fleet/docs/',
  srcDir: 'pages',
  cleanUrls: true,
  transformPageData(page) {
    const file = page.relativePath === 'index.md' ? 'team-simulators.md' : page.relativePath
    const description = descriptions.get(file)
    if (description) return { description }
  },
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

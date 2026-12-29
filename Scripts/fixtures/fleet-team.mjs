// Disposable demo only. Two fixture administrators race the same member
// change without mocking the hub or intercepting the browser's response.
import assert from 'node:assert/strict'
import { randomBytes } from 'node:crypto'
import { browser } from './fleet-browser.mjs'

const role = 'select[aria-label="Role for Tester"]'
const actions = 'button[aria-label="Actions for tester@example.com"]'

// Run in the browser. Use a generated image with distinct dimensions for each format.
async function chooseWorkspaceLogo(kind) {
    const type = kind === 'png' || kind === 'invalid' ? 'image/png' : 'image/jpeg'
    const canvas = document.createElement('canvas')
    canvas.width = kind === 'png' ? 32 : 24
    canvas.height = kind === 'png' ? 24 : 32
    const context = canvas.getContext('2d')
    context.fillStyle = kind === 'png' ? '#123456' : '#a02040'
    context.fillRect(0, 0, canvas.width, canvas.height)
    const data = kind === 'invalid' ? 'incomplete' : kind === 'oversized' ? new Uint8Array(2 * 1024 * 1024 + 1)
        : await new Promise(resolve => canvas.toBlob(resolve, type))
    const transfer = new DataTransfer()
    transfer.items.add(new File([data], 'workspace', { type }))
    const input = document.querySelector('#logo-file')
    input.files = transfer.files
    performance.clearResourceTimings()
    await input.onchange()
    const requests = performance.getEntriesByName(location.origin + '/api/account/logo')
    return {
        statuses: requests.map(request => request.responseStatus),
        failed: document.querySelector('#message').classList.contains('failure'),
        path: document.querySelector('#logo-preview').getAttribute('src'),
    }
}

function workspaceImages({ path, team, size }) {
    const images = [document.querySelector('.fleet-account .fleet-brand')]
    if (team) images.push(document.querySelector('#logo-preview'))
    if (!images.every(image => image?.getAttribute('src') === path && image.naturalWidth > 0
        && (!size || (image.naturalWidth === size[0] && image.naturalHeight === size[1])))) return null
    return {
        visible: images.every(image => image.checkVisibility({ visibilityProperty: true, opacityProperty: true })
            && image.offsetWidth > 0 && image.offsetHeight > 0),
        overflow: document.documentElement.scrollWidth > innerWidth + 1,
    }
}

export async function checkWorkspaceAppearance({ context, origin, account, until, width, height }) {
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
    const admin = browser()
    const viewer = browser()
    const join = async (client, role, name) => {
        const invite = await account({ action: 'invite', role, email: role + '-appearance@example.com' })
        client.login(origin, { action: 'accept', secret: invite.link.split('#')[1], name,
            password: randomBytes(24).toString('hex') })
        client.run(['set', 'viewport', String(width), String(height)])
    }
    const check = async (client, path, size) => {
        const expectation = JSON.stringify({ path, team: client === admin, size })
        const state = await until('workspace logo', () => client.evaluate('(' + workspaceImages.toString() + ')(' + expectation + ')'))
        assert.deepEqual(state, { visible: true, overflow: false })
    }
    const choose = kind => admin.evaluate('(' + chooseWorkspaceLogo.toString() + ')(' + JSON.stringify(kind) + ')')
    const icon = '/fleet-icon.png'
    try {
        await join(admin, 'admin', 'Reviewer')
        admin.run(['open', origin + '/account#team'])
        await check(admin, icon)
        await account({ action: 'workspace', name: 'Sample Studio' })
        admin.run(['reload'])
        await check(admin, icon)
        assert.equal(admin.evaluate('document.querySelector("#workspace-form input").value'), 'Sample Studio')
        const first = choose('png')
        assert.match(first.path, /^\/api\/account\/logo\/[a-zA-Z0-9_-]+$/)
        assert.deepEqual(first.statuses, [200])
        assert.equal(first.failed, false)
        await check(admin, first.path, [32, 24])
        for (const [kind, statuses] of [['oversized', []], ['invalid', [400]]]) {
            assert.deepEqual(choose(kind), { failed: true, statuses, path: first.path })
            admin.run(['reload'])
            await check(admin, first.path, [32, 24])
        }
        const next = choose('jpeg')
        assert.deepEqual(next.statuses, [200])
        assert.equal(next.failed, false)
        assert.notEqual(next.path, first.path)
        admin.run(['reload'])
        await check(admin, next.path, [24, 32])
        await join(viewer, 'viewer', 'Reader')
        await check(viewer, next.path, [24, 32])
        viewer.run(['click', '.fleet-account'])
        await until('workspace in the member menu', () => viewer.evaluate(
            'document.querySelector(".fleet-account-info")?.innerText.includes("Sample Studio") === true'))
        admin.run(['click', '#remove-logo'])
        await check(admin, icon)
        viewer.run(['reload'])
        await check(viewer, icon)
        context.diagnostic('Workspace ' + width + 'px, PNG and JPEG replaced, refusals preserved the logo')
    } finally {
        try { viewer.run(['close']) } finally { admin.run(['close']) }
    }
}

export async function checkTeamRefusal({ context, origin, account, qaAccess, until, action, width, height }) {
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
    const qa = await qaAccess()
    const invite = await account({ action: 'invite', role: 'admin', email: 'reviewer@example.com' })
    const admin = browser()
    try {
        admin.login(origin, {
            action: 'accept', secret: invite.link.split('#')[1], name: 'Reviewer',
            password: randomBytes(24).toString('hex'),
        })
        admin.run(['set', 'viewport', String(width), String(height)])
        admin.run(['open', origin + '/account#team'])
        const target = action === 'role' ? role : actions
        const query = selector => 'document.querySelector(' + JSON.stringify(selector) + ')'
        const id = await until('editable QA member', () => admin.evaluate(
            query(target) + '?.closest("[data-member]")?.dataset.member ?? null'))
        assert.equal(admin.evaluate(query(role) + '.value'), 'qa')
        admin.run(['focus', target])
        if (action === 'role') {
            admin.run(['select', role, 'developer'])
        } else {
            admin.run(['press', 'Enter'])
            admin.run(['find', 'role', 'menuitem', 'click', '--name', 'Remove member…', '--exact'])
        }
        await until('team change confirmation', () => admin.evaluate(
            'document.querySelector("dialog[open] #member-change")?.textContent.includes("Tester") === true'))

        // The other administrator removes this exact account while the
        // confirmation is open. A stale submission must receive the real 400.
        await account({ action: 'remove', id })
        await qa.denied()
        admin.run(['press', 'Tab'])
        const confirm = action === 'role' ? 'Change role' : 'Remove member'
        assert.ok(admin.evaluate('document.activeElement?.textContent === ' + JSON.stringify(confirm)))
        admin.evaluate('performance.clearResourceTimings(), true')
        admin.run(['press', 'Enter'])
        // Members renders a failed change in the roster, even when the row is gone.
        await until('member change refusal', () => admin.evaluate(
            'document.querySelector("#members [role=alert]")?.textContent.trim() === "No such team member."'
            + ' && !!document.querySelector("#members select:enabled")'))
        const result = admin.evaluate(`(() => {
            const message = document.querySelector('#members [role=alert]')
            const focus = document.activeElement
            const rows = [...document.querySelectorAll('#members [data-member]')]
            const stale = rows.some(row => row.dataset.member === ${JSON.stringify(id)})
            const requests = performance.getEntriesByType('resource').filter(r => r.name === location.origin + '/api/account')
            const visible = node => {
                const b = node.getBoundingClientRect()
                return node.checkVisibility({ visibilityProperty: true, opacityProperty: true })
                    && b.width > 0 && b.height > 0 && b.left >= 0 && b.right <= innerWidth && b.top >= 0 && b.bottom <= innerHeight
            }
            return {
                statuses: requests.map(r => r.responseStatus), members: rows.length, stale,
                messageVisible: visible(message), focusVisible: visible(focus),
                focusRestored: focus.matches(${JSON.stringify(action === 'role' ? '#members select:enabled' : '#members button:enabled')}),
                confirmedClosed: !document.querySelector('dialog[open]'),
                falseSuccess: document.querySelector('#message').textContent.includes('Saved.'),
                unchanged: [...document.querySelectorAll('#members select')].every(select => select.value !== 'developer'),
            }
        })()`)
        context.diagnostic('Team ' + action + ' ' + width + 'px ' + JSON.stringify(result))
        assert.equal(result.statuses[0], 400)
        assert.ok(result.confirmedClosed && !result.falseSuccess && result.unchanged)
        assert.ok(result.focusRestored && result.focusVisible, 'focus lost after a refused team change')
        assert.ok(result.messageVisible, 'the refusal is outside the viewport')
        assert.ok(!result.stale, 'a refused change left the removed member actionable')
        assert.equal(result.members, 2)
        assert.deepEqual(result.statuses, [400, 200], 'expected one refusal then a roster refresh')
    } finally {
        admin.run(['close'])
    }
}

// Proxy errors may arrive with no JSON. Exercise the served account.js
// separately from the real 400 race, without sending any more mutations.
export async function checkTeamProxyErrors({ origin, account, until }) {
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
    const invite = await account({ action: 'invite', role: 'admin', email: 'reviewer@example.com' })
    const admin = browser()
    try {
        admin.login(origin, {
            action: 'accept', secret: invite.link.split('#')[1], name: 'Reviewer',
            password: randomBytes(24).toString('hex'),
        })
        admin.run(['open', origin + '/account#team'])
        await until('team ready', () => admin.evaluate('!!document.querySelector("#members select:enabled")'))
        const results = admin.evaluate(`(async () => {
            const original = window.fetch
            const replies = []
            try {
                for (const [status, body] of [[502, ''], [503, '<html>unavailable</html>'],
                    [403, '{"error":" "}'], [400, '{"error":"Role refused."}'], [200, '{}']]) {
                    const calls = []
                    window.fetch = async (url, options) => {
                        calls.push([url, options.method ?? 'GET', options.mode, options.referrerPolicy])
                        if (options.method === 'POST') return new Response(body, { status })
                        throw new Error('offline')
                    }
                    const control = document.createElement('button')
                    const saved = await submit(control, 'role', {id: 'fixture', role: 'developer'})
                    const message = document.getElementById('message')
                    replies.push({ calls, saved, disabled: control.disabled,
                        message: message.textContent, warning: message.classList.contains('failure') })
                }
                return replies
            } finally {
                window.fetch = original
            }
        })()`)
        const errors = ['Account request failed (HTTP 502).', 'Account request failed (HTTP 503).',
            'Account request failed (HTTP 403).', 'Role refused.']
        assert.equal(results.length, 5)
        for (const [i, result] of results.entries()) {
            assert.deepEqual(result.calls, [
                ['/api/account', 'POST', 'same-origin', 'strict-origin'],
                ['/api/account', 'GET', 'same-origin', 'no-referrer'],
            ])
            assert.ok(!result.disabled && result.warning)
            assert.equal(result.saved, i === 4)
            assert.equal(result.message, i === 4 ? 'Saved. Reload the page to see the latest team.'
                : errors[i] + ' Reload the page to check the team.')
        }
    } finally {
        admin.run(['close'])
    }
}

// Run inside an isolated fixture origin. Produce a real, silent WebM from
// generated pixels only. Neither the camera nor the desktop is captured.
async function uploadReview(archive) {
    const upload = async (path, file, name, fields = {}) => {
        const body = new FormData()
        for (const [key, value] of Object.entries(fields)) body.append(key, value)
        body.append('file', file, name)
        const response = await fetch('/api/v1/' + path, { method: 'POST', body, redirect: 'error' })
        if (!response.ok) throw new Error(path + ' upload failed: ' + response.status)
        return response.json()
    }
    const zip = new Blob([Uint8Array.from(atob(archive), ch => ch.charCodeAt(0))])
    const build = await upload('builds', zip, 'Notes.app.zip')
    const canvas = document.createElement('canvas')
    canvas.width = canvas.height = 64
    const context = canvas.getContext('2d')
    context.fillStyle = '#123456'
    context.fillRect(0, 0, 64, 64)
    const image = await new Promise(resolve => canvas.toBlob(resolve))
    const note = await upload('comments', image, 'note.png', { build_id: build.id, body: 'Please check the title' })
    const stream = canvas.captureStream(12)
    const movie = await new Promise((resolve, reject) => {
        const recorder = new MediaRecorder(stream, { mimeType: 'video/webm' })
        const chunks = []
        recorder.ondataavailable = event => chunks.push(event.data)
        recorder.onerror = () => reject(new Error('Recording failed'))
        recorder.onstop = () => resolve(new Blob(chunks))
        recorder.start()
        context.fillStyle = '#00bdaa'
        context.fillRect(8, 8, 48, 48)
        setTimeout(() => recorder.stop(), 350)
    }).finally(() => stream.getTracks().forEach(track => track.stop()))
    const recording = await upload('recordings/upload?buildId=' + build.id, movie, 'clip.webm')
    return { build: build.id, note: note.id, recording: recording.url, bytes: movie.size }
}

export async function checkContributorRemoval({ context, origin, account, archive, until, width, height }) {
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
    const admin = browser()
    const writer = browser()
    async function join(client, role, name, email) {
        const invite = await account({ action: 'invite', role, email })
        client.login(origin, { action: 'accept', secret: invite.link.split('#')[1], name,
            password: randomBytes(24).toString('hex') })
        client.run(['set', 'viewport', String(width), String(height)])
    }
    try {
        await join(writer, 'qa', 'Tester', 'tester@example.com')
        const data = writer.evaluate('(' + uploadReview.toString() + ')(' + JSON.stringify(archive().toString('base64')) + ')')
        assert.equal(data.build, 1)
        assert.equal(data.note, 1)
        assert.ok(data.bytes > 0)
        await join(admin, 'admin', 'Reviewer', 'reviewer@example.com')
        async function inspect(removed) {
            admin.run(['open', origin + '/?build=1#comment-1'])
            await until('retained comment and image', () => admin.evaluate(
                'document.querySelector("#fleet-review #comment-1 img")?.naturalWidth === 64'))
            const article = admin.evaluate(`(() => {
                const root = document.querySelector('#fleet-review')
                const note = root.querySelector('#comment-1')
                return {
                    author: note.querySelector('strong').innerText,
                    text: note.querySelector('p').innerText,
                    image: note.querySelector('img').alt,
                    detail: root.querySelector('article h2 + div').innerText,
                    overflow: document.documentElement.scrollWidth > window.innerWidth + 1,
                }
            })()`)
            assert.equal(article.author, removed ? 'Removed member' : 'Tester')
            assert.equal(article.image, 'Image from ' + article.author)
            assert.equal(article.text, 'Please check the title')
            assert.equal(article.detail.includes('Tester'), !removed)
            assert.ok(article.detail && !article.detail.trim().startsWith('·'))
            assert.ok(!article.overflow, 'build review overflows its viewport')
            admin.run(['find', 'role', 'button', 'click', '--name', 'Recordings', '--exact'])
            await until('retained recording', () => admin.evaluate(
                '!!document.querySelector("#fleet-review a[download][aria-label]")'))
            const result = admin.evaluate(`(async () => {
                const link = document.querySelector('#fleet-review a[download][aria-label]')
                const response = await fetch(link.href, {redirect: 'error'})
                return { status: response.status, bytes: (await response.blob()).size, path: link.pathname,
                    label: link.getAttribute('aria-label'), author: link.closest('article').querySelector('strong')?.innerText ?? '' }
            })()`)
            assert.equal(result.status, 200)
            assert.equal(result.bytes, data.bytes)
            assert.equal(result.path, data.recording)
            // A retained recording uses the same masked name as the comment.
            assert.equal(result.author, article.author)
            assert.equal(result.label, 'Download recording by ' + article.author)
        }
        await inspect(false)
        admin.run(['open', origin + '/account#team'])
        await until('removable contributor', () => admin.evaluate('!!document.querySelector(' + JSON.stringify(actions) + ')'))
        admin.run(['focus', actions])
        admin.run(['press', 'Enter'])
        admin.run(['find', 'role', 'menuitem', 'click', '--name', 'Remove member…', '--exact'])
        await until('matching contributor', () => admin.evaluate(
            'document.querySelector("dialog[open] #member-change")?.textContent.includes("Tester") === true'))
        admin.run(['press', 'Tab'])
        assert.equal(admin.evaluate('document.activeElement.textContent'), 'Remove member')
        admin.run(['press', 'Enter'])
        await until('revoked browser session', () => writer.evaluate(
            '(async () => (await fetch("/api/v1/builds/1", {cache:"no-store"})).status === 401)()'))
        await until('updated roster', () => admin.evaluate('!document.querySelector(' + JSON.stringify(actions)
            + ') && document.querySelectorAll("#members [data-member]").length === 2 && !document.querySelector("dialog[open]")'))
        await inspect(true)
        context.diagnostic('Review after removal ' + width + 'px, image and ' + data.bytes + ' recording bytes retained')
    } finally {
        try { writer.run(['close']) } finally { admin.run(['close']) }
    }
}

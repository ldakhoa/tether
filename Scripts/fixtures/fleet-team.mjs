// Disposable demo only. Two fixture administrators race the same member
// change without mocking the hub or intercepting the browser's response.
import assert from 'node:assert/strict'
import { randomBytes } from 'node:crypto'
import { browser } from './fleet-browser.mjs'

const role = 'select[aria-label="Role for Tester"]'
const actions = 'button[aria-label="Actions for tester@example.com"]'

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
        await until('member change refusal', () => admin.evaluate(
            'document.querySelector("#message.failure[role=status]")?.textContent.includes("No such team member.") === true'
            + ' && !!document.querySelector("#members select:enabled")'))
        const result = admin.evaluate(`(() => {
            const message = document.querySelector('#message')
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
                falseSuccess: message.textContent.includes('Saved.'),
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
                        calls.push([url, options.method ?? 'GET'])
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
            assert.deepEqual(result.calls, [['/api/account', 'POST'], ['/api/account', 'GET']])
            assert.ok(!result.disabled && result.warning)
            assert.equal(result.saved, i === 4)
            assert.equal(result.message, i === 4 ? 'Saved. Reload the page to see the latest team.'
                : errors[i] + ' Reload the page to check the team.')
        }
    } finally {
        admin.run(['close'])
    }
}

// Runs the steps of a check one after another. A failed step does not end the run: the steps that
// need it are skipped, the others still run, so one run tells as much as it can.
import { appendFileSync } from 'node:fs'
import { setTimeout as delay } from 'node:timers/promises'

// Every token of a hub is 43 URL-safe characters, and an emulator writes the token of its control
// port into its own files.
const TOKENS = [/(?<![\w-])(?:thub_host_)?[\w-]{43}(?![\w-])/g, /(?<=grpc\.token=)\S+/g]

/// Takes secrets out of a text: the known ones first, then whatever looks like a token.
export class Scrubber {
    #known = new Set()

    add(secret) {
        const text = String(secret ?? '').trim()
        if (text.length < 8) throw new Error('A secret this short would hide half of the output.')
        this.#known.add(text)
        return text
    }

    clean(text) {
        let clean = String(text)
        for (const secret of this.#known) clean = clean.replaceAll(secret, '<secret>')
        for (const pattern of TOKENS) clean = clean.replace(pattern, '<secret>')
        return clean
    }
}

export class Steps {
    results = []

    constructor({ say = console.log, deadline = Infinity, now = Date.now, annotate = false } = {}) {
        Object.assign(this, { say, deadline, now, annotate })
    }

    passed(id) {
        return this.results.some(result => result.id === id && result.state === 'ok')
    }

    /// `work` may return a short note for the line of the step. Returns whether it passed.
    async run(id, title, { needs = [], onFailure } = {}, work) {
        const missing = needs.filter(need => !this.passed(need))
        const began = this.now()
        const finish = (state, note) => {
            const seconds = Math.round((this.now() - began) / 1000)
            this.results.push({ id, title, state, seconds, note })
            this.say(`${state.padEnd(5)} ${id}: ${title}${state === 'skip' ? '' : ` (${seconds} s)`}` +
                (note ? `\n      ${note.replaceAll('\n', '\n      ')}` : ''))
            return state === 'ok'
        }
        if (missing.length) return finish('skip', `needs ${missing.join(', ')}`)
        if (began >= this.deadline) return finish('skip', 'the time for this check is over')
        try {
            const note = await work()
            return finish('ok', note ? String(note).trim() : '')
        } catch (error) {
            finish('FAIL', String(error?.message ?? error).trim().slice(0, 4000))
            if (this.annotate) this.say(`::error title=Fleet Linux worker::${id}: ${title}`)
            try {
                await onFailure?.()
            } catch (more) {
                this.say(`      (looking closer failed: ${more.message})`)
            }
            return false
        }
    }

    get failed() {
        return this.results.some(result => result.state !== 'ok')
    }

    /// A table for the summary page of a CI job.
    summary(title, clean = text => text) {
        const cell = text => clean(text).split('\n')[0].slice(0, 300).replaceAll('|', '\\|')
        const rows = this.results.map(({ id, title, state, seconds, note }) =>
            `| ${state} | ${cell(`${id}: ${title}`)} | ${seconds} s | ${cell(note ?? '') || 'none'} |`)
        return [`### ${title}`, '', '| Result | Step | Time | Note |', '| --- | --- | --- | --- |', ...rows, ''].join('\n')
    }

    writeSummary(file, title, clean) {
        if (file) appendFileSync(file, this.summary(title, clean) + '\n')
    }
}

/// Asks `check` once a second until it returns something, at most `seconds` long.
export async function until(what, seconds, check, pause = 1000) {
    const end = Date.now() + seconds * 1000
    let reason = ''
    for (;;) {
        try {
            const value = await check()
            if (value) return value
        } catch (error) {
            // A check that throws `final` knows that waiting does not help.
            if (error.final) throw error
            reason = `: ${error.message}`
        }
        if (Date.now() >= end) throw new Error(`Waited ${seconds} s for ${what}${reason}`)
        await delay(pause)
    }
}

/// Whether a process is one of the helpers that Google's emulator program leaves behind for a
/// moment: the watchdog of its own end, and the settings it sends with an adb of its own. A worker
/// points that adb at port 1, where no server can run, so it reaches no device. A name in brackets
/// is a process that has ended and gives its memory back: `ps` finds no arguments any more.
export function emulatorHelper(args) {
    return /\/emulator -kill \d+ -sleep \d+$/.test(args) || /\/adb -s emulator-\d+ shell /.test(args) ||
        /^(\S*\/)?adb -L tcp:(localhost:)?1 fork-server server\b/.test(args) ||
        /<defunct>$/.test(args) || /^\[[^\]/]+\]$/.test(args)
}

/// The words and names on a screen, from what `device elements` prints.
export function shownWords(text) {
    return [...text.matchAll(/"(?:label|value|identifier)":"((?:[^"\\]|\\.)+)"/g)].map(match => match[1])
}

export function final(message) {
    return Object.assign(new Error(message), { final: true })
}

/// The commands in the comment at the top of a unit that `service print --system` prints.
export function commandsInUnit(text) {
    return text.split('\n').filter(line => line.startsWith('#   '))
        .map(line => line.slice(4).trim())
        .filter(line => !line.startsWith('save this as '))
}

/// The nftables table of the configuration guide, with further ports the account may open.
export function firewallTable(guide, ports = []) {
    const table = /```text\n(table inet tether_fleet \{[\s\S]*?\n\})\n```/.exec(guide)?.[1]
    if (!table) throw new Error('The configuration guide has no table inet tether_fleet.')
    const open = /tcp dport \{ ([^}]*) \} accept/
    if (!open.test(table)) throw new Error('The table has no line for the ports of the emulators.')
    return table.replace(open, (_, list) => `tcp dport { ${[list.trim(), ...ports].join(', ')} } accept`)
}

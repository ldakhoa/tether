// The harness collects stderr before calling this helper. Require a complete
// log line so that a data chunk ending mid-port cannot advertise a wrong hub.
export function listening(hub, timeoutMs) {
    const start = performance.now()
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => finish('timed out'), timeoutMs)
        function finish(reason, address) {
            clearTimeout(timer)
            hub.stderr.off('data', check)
            hub.off('exit', check)
            hub.off('error', failed)
            if (reason) {
                // Never include stderr, paths or process arguments in CI failures.
                const elapsed = Math.round(performance.now() - start)
                reject(new Error(`Loopback hub startup ${reason} after ${elapsed} ms`))
            } else resolve(address)
        }
        function failed() { finish('failed to spawn') }
        function check() {
            if (hub.signalCode !== null) return finish('terminated by signal')
            if (hub.exitCode !== null) return finish(`exited with code ${hub.exitCode}`)
            const port = /the hub listens on 127\.0\.0\.1:([1-9]\d{0,4})\r?\n/.exec(hub.errors)?.[1]
            if (port && Number(port) <= 65535) finish(null, '127.0.0.1:' + port)
        }
        hub.stderr.on('data', check)
        hub.on('exit', check)
        hub.on('error', failed)
        check()
    })
}

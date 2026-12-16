// Loaded before navigation in an isolated, opt-in loopback Chrome session.
// Count whole messages, not the inner protocol frames or the relay chunks.
// Export only counts, sizes and times, never URLs, payloads or key codes.
(() => {
    if (location.protocol !== 'http:' || location.hostname !== '127.0.0.1' ||
        location.pathname !== '/h/demo/' || window.top !== window) return

    // Use the page's bounded video timeline. Enabling it here also covers
    // the first socket, before the page has finished pairing.
    const url = new URL(location.href)
    url.searchParams.set('bench', '1')
    history.replaceState(history.state, '', url)

    const distribution = () => ({ count: 0, maxBytes: 0 })
    const sample = { sockets: 0, errors: 0, received: distribution(), sent: distribution(),
        key: distribution(), delta: distribution() }
    function add(counter, size, record = sample) {
        if (!Number.isSafeInteger(size) || size < 1) {
            record.errors++
            return
        }
        counter.count++
        counter.maxBytes = Math.max(counter.maxBytes, size)
    }
    window.__fleetSizes = () => {
        const result = structuredClone(sample)
        const timeline = window.tetherBench?.snapshot()
        if (!timeline) return result
        for (const frame of timeline.frames) {
            add(frame.keyframe ? result.key : result.delta, frame.bytes, result)
            if (frame.keyframe && result.firstKeyMs === undefined) result.firstKeyMs = frame.arrivedMs
            if (frame.decodedMs !== undefined && frame.drawnMs !== undefined &&
                (result.firstDrawMs === undefined || frame.drawnMs < result.firstDrawMs)) {
                result.firstDrawMs = frame.drawnMs
            }
        }
        result.keyframeRequests = timeline.keyframeRequests.length
        return result
    }
    window.WebSocket = new Proxy(WebSocket, {
        construct(target, args, ctor) {
            const socket = Reflect.construct(target, args, ctor)
            if (socket.url !== 'ws://' + location.host + '/h/demo/ws') return socket
            sample.sockets++
            socket.addEventListener('message', event => add(sample.received, event.data?.byteLength))
            socket.addEventListener('error', () => sample.errors++)
            const send = socket.send
            socket.send = function (data) {
                const bytes = data?.byteLength
                const result = send.call(this, data)
                if (this.readyState === WebSocket.OPEN) add(sample.sent, bytes)
                else sample.errors++
                return result
            }
            return socket
        },
    })
})()

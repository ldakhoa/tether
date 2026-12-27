// For a single signed-in test tab, after its own Android screen is in view.
// Observe draws to that canvas. The report has counts and elapsed time only.
export function observe(canvas) {
    const context = canvas.getContext('2d')
    const draw = context.drawImage
    const preview = document.createElement('canvas')
    preview.width = 90
    preview.height = 200
    const tiny = preview.getContext('2d', { willReadFrequently: true })
    const sample = source => {
        tiny.drawImage(source, 0, 0, 90, 200)
        const rgba = tiny.getImageData(0, 0, 90, 200).data
        const gray = new Uint8Array(18000)
        for (let i = 0, j = 0; j < gray.length; i += 4, j++) {
            gray[j] = Math.round(0.299 * rgba[i] + 0.587 * rgba[i + 1] + 0.114 * rgba[i + 2])
        }
        return gray
    }
    let before, began, stats
    const event = e => { if (stats) stats[e.type]++ }
    const types = ['pointerdown', 'pointermove', 'pointerup']
    for (const type of types) window.addEventListener(type, event, true)
    context.drawImage = function (...args) {
        draw.apply(this, args)
        if (!stats) return
        stats.draws++
        if (!before) return
        const at = performance.now()
        const now = sample(canvas)
        let difference = 0
        for (let i = 0; i < now.length; i++) difference += Math.abs(now[i] - before[i])
        if (difference / now.length > 0.5) stats.changes++
        before = now
        stats.samplingMs += performance.now() - at
    }
    window.measure = {
        start(visible) {
            before = visible && sample(canvas)
            stats = { draws: 0, changes: visible ? 0 : null, samplingMs: 0, pointerdown: 0, pointermove: 0, pointerup: 0 }
            began = performance.now()
        },
        end() {
            const result = { ...stats, seconds: (performance.now() - began) / 1000 }
            stats = before = null
            return result
        },
        stop() {
            context.drawImage = draw
            for (const type of types) window.removeEventListener(type, event, true)
            delete window.measure
        },
    }
}

// Only for the fresh, loopback-only hub created by the image workflow.
import assert from 'node:assert/strict'
import { randomBytes } from 'node:crypto'
import { once } from 'node:events'
import test from 'node:test'

test('the packaged hub serves Web Remote and authenticates a watch subscription', { timeout: 20_000 }, async t => {
  const origin = 'http://127.0.0.1:48641'
  let cookie = ''
  async function request(path, body) {
    const response = await fetch(origin + path, {
      method: body ? 'POST' : 'GET',
      headers: { origin, cookie, 'content-type': 'application/json' },
      body: body && JSON.stringify(body),
      signal: AbortSignal.timeout(5000),
      redirect: 'error',
    })
    assert.ok(response.ok, `${path} returned ${response.status}`)
    cookie = response.headers.get('set-cookie')?.split(';')[0] ?? cookie
    return response
  }
  await request('/api/account', {
    action: 'setup', name: 'Admin', email: 'admin@example.org', password: randomBytes(32).toString('hex'),
  })
  assert.ok(cookie)
  await request('/api/account', { action: 'token', name: 'packaged', host: true, write: false })
  const page = await (await request('/h/packaged/')).text()
  const assets = [...page.matchAll(/(?:src|href)="\.\/(assets\/[\w.-]+\.(?:js|css))"/g)].map(match => match[1])
  for (const type of ['js', 'css']) {
    assert.ok(assets.some(asset => asset.endsWith('.' + type)))
  }
  for (const asset of assets) {
    assert.ok((await (await request('/h/packaged/' + asset)).arrayBuffer()).byteLength)
  }

  if (process.env.CHECK_EARLIER_CLIENT === '1') {
    const { compareClients } = await import('../../../Scripts/fixtures/fleet-linux-worker/clients.mjs')
    const device = await (await request('/api/account', {
      action: 'token', name: 'Reader', host: false, write: false, devices: true,
    })).json()
    t.diagnostic(await compareClients(origin, device.token, null))
  }

  const writer = await (await request('/api/account', {
    action: 'token', name: 'Publisher', host: false, write: true,
  })).json()
  async function firstMessage(path, headers) {
    const socket = new WebSocket('ws://127.0.0.1:48641' + path, { headers })
    t.after(() => socket.close())
    const [message] = await once(socket, 'message', { signal: AbortSignal.timeout(5000) })
    return { socket, ready: JSON.parse(message.data) }
  }
  const { socket: publisher, ready: { id } } = await firstMessage('/api/v1/watch', { authorization: 'Bearer ' + writer.token })
  assert.ok(id)
  const watch = '/api/watch/' + id
  assert.equal((await fetch(origin + watch, { headers: { origin } })).status, 401)
  const { socket: viewer, ready } = await firstMessage(watch, { origin, cookie })
  assert.equal(ready.state, 'live')
  viewer.binaryType = 'arraybuffer'
  const frame = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64')
  const next = once(viewer, 'message', { signal: AbortSignal.timeout(5000) })
  publisher.send(frame)
  const [received] = await next
  assert.deepEqual(Buffer.from(received.data), frame)
})

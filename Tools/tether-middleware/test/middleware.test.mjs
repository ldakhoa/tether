import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { createServer, request } from 'node:http';
import { connect } from 'node:net';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { gzipSync } from 'node:zlib';
import { tetherMiddleware } from 'tether-middleware';

// The built page's addresses are relative to the page (Vite's base `./`), as in the real build.
const html = '<script type="module" src="./assets/page.js"></script><link href="./assets/style.css" rel="stylesheet">';
const js = [
  'globalThis.loadConfig = (page) => fetch(new URL("config.json", page).href);',
  'globalThis.webSocketURL = (page) => { const url = new URL("ws", page); url.protocol = url.protocol === "https:" ? "wss:" : "ws:"; return url.href; };',
  'globalThis.wasm = (script) => new URL("client.wasm", script).href;',
].join('');
const css = '.icon { background-image: url(icon.svg) }';
const wasm = gzipSync(Buffer.from([0, 97, 115, 109]));
const key = 'dGhlIHNhbXBsZSBub25jZQ==';
const accept = createHash('sha1').update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');

async function serve(t, callback, upgrade) {
  const sockets = new Set();
  const server = createServer(callback);
  server.on('connection', socket => {
    sockets.add(socket);
    socket.once('close', () => sockets.delete(socket));
  });
  if (upgrade) server.on('upgrade', upgrade);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(async () => {
    for (const socket of sockets) socket.destroy();
    if (server.listening) await new Promise(resolve => server.close(resolve));
  });
  return { server, port: server.address().port, url: `http://127.0.0.1:${server.address().port}` };
}

function serveMiddleware(t, options, { next, upgrade } = {}) {
  const middleware = tetherMiddleware(options);
  return serve(t, (req, res) => {
    middleware(req, res, () => {
      if (next) return next(req, res);
      res.writeHead(404);
      res.end('next');
    });
  }, (req, socket, head) => {
    if (middleware.handleUpgrade(req, socket, head)) return;
    if (upgrade) return upgrade(req, socket, head);
    socket.destroy();
  });
}

function http(port, path, { method = 'GET', headers, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = request({ hostname: '127.0.0.1', port, path, method, headers }, async res => {
      try {
        const chunks = [];
        for await (const chunk of res) chunks.push(chunk);
        const bytes = Buffer.concat(chunks);
        resolve({ status: res.statusCode, headers: res.headers, body: bytes.toString(), bytes });
      } catch (error) {
        reject(error);
      }
    });
    req.setTimeout(3000, () => req.destroy(new Error('Test HTTP request timed out')));
    req.on('error', reject);
    req.end(body);
  });
}

function serveBrowser(t, requests, upgrade) {
  return serve(t, (req, res) => {
    requests.push({ path: req.url, method: req.method, headers: req.headers });
    const path = req.url.split('?')[0];
    const files = {
      '/': ['text/html', html],
      '/index.html': ['text/html', html],
      '/config.json': ['application/json', JSON.stringify({ hostId: 'test-host' })],
      '/assets/page.js': ['text/javascript', js],
      '/assets/style.css': ['text/css', css],
      '/assets/client.wasm': ['application/wasm', wasm],
    };
    if (!Object.hasOwn(files, path)) {
      res.writeHead(404);
      return res.end('upstream missing');
    }
    const [type, body] = files[path];
    res.writeHead(200, {
      'Content-Type': type,
      'Content-Length': Buffer.byteLength(body),
      'Content-Security-Policy': `script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' ws://${req.headers.host} wss://${req.headers.host}; frame-ancestors 'none'`,
      'Cache-Control': path.startsWith('/assets/') ? 'public, max-age=31536000, immutable' : 'no-cache',
      Etag: '"original"',
      Vary: 'Accept-Encoding',
      'X-Content-Type-Options': 'nosniff',
      ...(path.endsWith('.wasm') ? { 'Content-Encoding': 'gzip' } : {}),
    });
    res.end(req.method === 'HEAD' ? undefined : body);
  }, upgrade);
}

async function rawUpgrade(t, port, path, { headers = [], head = Buffer.alloc(0) } = {}) {
  const socket = connect(port, '127.0.0.1');
  t.after(() => socket.destroy());
  socket.setTimeout(3000, () => socket.destroy(new Error('Test upgrade timed out')));
  const reader = socket.iterator({ destroyOnReturn: false });
  let buffered = Buffer.alloc(0);

  async function take(size) {
    let end = size(buffered);
    while (end === -1) {
      const next = await reader.next();
      assert.equal(next.done, false, 'socket ended before the complete message arrived');
      buffered = Buffer.concat([buffered, next.value]);
      end = size(buffered);
    }
    const bytes = buffered.subarray(0, end);
    buffered = buffered.subarray(end);
    return bytes;
  }

  const lines = [
    `GET ${path} HTTP/1.1`, `Host: 127.0.0.1:${port}`, 'Connection: Upgrade', 'Upgrade: websocket',
    `Sec-WebSocket-Key: ${key}`, 'Sec-WebSocket-Version: 13', ...headers, '', '',
  ];
  socket.write(Buffer.concat([Buffer.from(lines.join('\r\n')), head]));
  const reply = await take(bytes => {
    const index = bytes.indexOf('\r\n\r\n');
    return index === -1 ? -1 : index + 4;
  });
  return {
    reply: reply.toString(),
    read: length => take(bytes => bytes.length < length ? -1 : length),
    socket,
  };
}

test('passes unrelated HTTP paths and upgrades through unchanged', async t => {
  const dev = await serveMiddleware(t, {}, {
    next: (req, res) => res.end(`dev ${req.url}`),
    upgrade: (req, socket, head) => {
      assert.equal(req.url, '/hot?x=1');
      assert.equal(head.toString(), 'hot');
      assert.equal(socket.destroyed, false);
      socket.end('HTTP/1.1 418 Other upgrade\r\nContent-Length: 0\r\n\r\n');
    },
  });
  for (const path of ['/', '/config.json', '/assets/page.js', '/.tether-extra/', '/app?url=/.tether']) {
    assert.equal((await http(dev.port, path)).body, `dev ${path}`);
  }
  assert.match((await rawUpgrade(t, dev.port, '/hot?x=1', { head: Buffer.from('hot') })).reply, /^HTTP\/1.1 418 /);
});

test('mounts the real browser URL patterns, including hashed assets, config, and WebSocket', async t => {
  const requests = [];
  const upstream = await serveBrowser(t, requests);
  const dev = await serveMiddleware(t, { basePath: '/app/.preview///', target: upstream.url });
  const base = '/app/.preview';
  const redirect = await http(dev.port, `${base}?bench=1`);
  assert.equal(redirect.status, 308);
  assert.equal(redirect.headers.location, `${base}/?bench=1`);
  assert.equal(requests.length, 0);

  const page = await http(dev.port, `${base}/?bench=1`, {
    headers: { 'X-Forwarded-Proto': 'https', 'Accept-Encoding': 'gzip, br', 'If-None-Match': '"original"' },
  });
  assert.equal(page.status, 200);
  // Passed on as served: only the policy's WebSocket source changes.
  assert.equal(page.body, html);
  assert.equal(page.headers.etag, '"original"');
  assert.equal(page.headers['x-content-type-options'], 'nosniff');
  assert.equal(page.headers['content-security-policy'], `script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' wss://127.0.0.1:${dev.port}; frame-ancestors 'none'`);
  assert.equal(requests[0].path, '/?bench=1');
  assert.equal(requests[0].headers.host, new URL(upstream.url).host);
  assert.equal(requests[0].headers['accept-encoding'], 'gzip, br');
  assert.equal(requests[0].headers['if-none-match'], '"original"');
  assert.equal(requests[0].headers['x-forwarded-proto'], undefined);

  const config = await http(dev.port, `${base}/config.json?label=../`);
  assert.deepEqual(JSON.parse(config.body), { hostId: 'test-host' });
  assert.equal(config.headers['cache-control'], 'no-cache');
  assert.equal(requests.at(-1).path, '/config.json?label=../');

  // The page's own relative addresses land under the mount path.
  const script = await http(dev.port, `${base}/assets/page.js`);
  const context = { fetch: path => path, URL };
  runInNewContext(script.body, context);
  const pageAddress = `https://dev.example${base}/?bench=1`;
  assert.equal(context.loadConfig(pageAddress), `https://dev.example${base}/config.json`);
  assert.equal(context.webSocketURL(pageAddress), `wss://dev.example${base}/ws`);
  assert.equal(context.wasm(`https://dev.example${base}/assets/page.js`), `https://dev.example${base}/assets/client.wasm`);
  assert.equal(script.headers['cache-control'], 'public, max-age=31536000, immutable');
  assert.equal((await http(dev.port, `${base}/assets/style.css`)).body, css);
  const binary = await http(dev.port, `${base}/assets/client.wasm`, { headers: { 'Accept-Encoding': 'gzip' } });
  assert.deepEqual(binary.bytes, wasm);
  assert.equal(binary.headers['content-encoding'], 'gzip');
  assert.equal(binary.headers.etag, '"original"');
  assert.equal(requests.at(-1).headers['accept-encoding'], 'gzip');

  const head = await http(dev.port, `${base}/index.html`, { method: 'HEAD' });
  assert.equal(head.status, 200);
  assert.equal(head.body, '');
  assert.equal(head.headers['content-type'], 'text/html');
  assert.equal(requests.at(-1).method, 'HEAD');
});

test('supports mounting at the root', async t => {
  const upstream = await serveBrowser(t, []);
  const dev = await serveMiddleware(t, { basePath: '/', target: upstream.url });
  const response = await http(dev.port, '/');
  assert.equal(response.status, 200);
  assert.equal(response.body, html);
  assert.equal(response.headers.etag, '"original"');
});

test('streams POST bodies and removes connection-specific and credential headers', async t => {
  const upstream = await serve(t, async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    res.setHeader('Connection', 'close, x-hop-response');
    res.setHeader('X-Hop-Response', 'ignored');
    res.end(JSON.stringify({ method: req.method, path: req.url, headers: req.headers, body }));
  });
  const dev = await serveMiddleware(t, { target: upstream.url });
  const response = await http(dev.port, '/.tether/submit', {
    method: 'POST',
    headers: { Connection: 'close, x-hop', 'X-Hop': 'drop', Cookie: 'session=test', Authorization: 'Bearer test' },
    body: 'upstream body',
  });
  assert.equal(response.status, 200);
  const received = JSON.parse(response.body);
  assert.equal(received.method, 'POST');
  assert.equal(received.path, '/submit');
  assert.equal(received.body, 'upstream body');
  assert.equal(received.headers['x-hop'], undefined);
  assert.equal(received.headers.cookie, undefined);
  assert.equal(received.headers.authorization, undefined);
  assert.equal(response.headers['x-hop-response'], undefined);
  assert.equal((await http(dev.port, '/.tether/submit', { method: 'PUT' })).status, 405);
});

test('rewrites the validated WebSocket handshake and relays frames and both upgrade heads', async t => {
  const maskedFrame = Buffer.from([0x82, 0x81, 0x12, 0x34, 0x56, 0x78, 0x63]);
  const welcomeFrame = Buffer.from([0x82, 0x01, 0x61]);
  const echoFrame = Buffer.from([0x82, 0x01, 0x62]);
  const upstream = await serveBrowser(t, [], (req, socket, head) => {
    assert.equal(req.url, '/ws?session=test');
    assert.equal(req.headers.host, new URL(upstream.url).host);
    assert.equal(req.headers.origin, upstream.url);
    assert.equal(req.headers['sec-websocket-key'], key);
    assert.equal(req.headers['sec-websocket-protocol'], 'tether.test');
    assert.equal(req.headers['tether-relay-token'], undefined);
    assert.equal(req.headers['x-forwarded-proto'], undefined);
    assert.equal(req.headers.cookie, undefined);
    socket.write(Buffer.concat([Buffer.from([
      'HTTP/1.1 101 Switching Protocols', 'Connection: Upgrade', 'Upgrade: websocket',
      `Sec-WebSocket-Accept: ${accept}`, 'Sec-WebSocket-Protocol: tether.test', '', '',
    ].join('\r\n')), welcomeFrame]));

    let frames = head;
    let echoed = 0;
    function receive(chunk) {
      frames = Buffer.concat([frames, chunk]);
      while (frames.length >= maskedFrame.length) {
        assert.deepEqual(frames.subarray(0, maskedFrame.length), maskedFrame);
        frames = frames.subarray(maskedFrame.length);
        socket.write(echoFrame);
        if (++echoed === 2) socket.end();
      }
    }
    socket.on('data', receive);
    receive(Buffer.alloc(0));
  });
  const dev = await serveMiddleware(t, { target: upstream.url });
  const { reply, read, socket } = await rawUpgrade(t, dev.port, '/.tether/ws?session=test', {
    headers: [
      `Origin: https://127.0.0.1:${dev.port}`, 'X-Forwarded-Proto: https',
      'Sec-WebSocket-Protocol: tether.test', 'Tether-Relay-Token: test', 'Cookie: session=test',
    ],
    head: maskedFrame,
  });
  assert.match(reply, /^HTTP\/1\.1 101 Switching Protocols\r\n/);
  assert.equal(/^sec-websocket-accept: (.+)\r$/im.exec(reply)?.[1], accept);
  assert.match(reply, /sec-websocket-protocol: tether\.test/i);
  assert.deepEqual(await read(welcomeFrame.length), welcomeFrame);
  assert.deepEqual(await read(echoFrame.length), echoFrame);
  socket.write(maskedFrame);
  assert.deepEqual(await read(echoFrame.length), echoFrame);
});

test('rejects wrong origins and unknown upgrade paths without connecting to Tether', async t => {
  const upstream = await serveBrowser(t, [], () => assert.fail('unexpected upstream upgrade'));
  const dev = await serveMiddleware(t, { target: upstream.url });
  const local = `http://127.0.0.1:${dev.port}`;
  for (const headers of [
    [], ['Origin: null'], ['Origin: http://example.com'], ['Origin: http://127.0.0.1:1'],
    [`Origin: https://127.0.0.1:${dev.port}`], [`Origin: ${local}/`],
    [`Origin: ${local}`, `Origin: ${local}`], ['Origin: http://example.com', 'X-Forwarded-Host: example.com'],
    [`Origin: https://127.0.0.1:${dev.port}`, 'X-Forwarded-Proto: https, http'],
  ]) {
    const { reply } = await rawUpgrade(t, dev.port, '/.tether/ws', { headers });
    assert.match(reply, /^HTTP\/1\.1 403 /, headers.join(', '));
  }
  assert.match((await rawUpgrade(t, dev.port, '/.tether/unknown')).reply, /^HTTP\/1\.1 404 /);
});

test('rejects raw, encoded, and ambiguous traversal before forwarding', async t => {
  const requests = [];
  const upstream = await serveBrowser(t, requests, () => assert.fail('unsafe upgrade reached the upstream'));
  const dev = await serveMiddleware(t, { target: upstream.url });
  for (const path of [
    '/.tether/../config.json', '/.tether/assets/./page.js', '/.tether/%2e%2E/config.json', '/.tether%2f../config.json',
    '/.tether/%252e%252e/config.json', '/.tether/assets%5c../config.json', '/.tether//config.json',
    '/.tether/assets/%00', '/.tether/assets/%zz', '/.tether/config.json#bad',
  ]) {
    assert.equal((await http(dev.port, path)).status, 400, path);
  }
  assert.match((await rawUpgrade(t, dev.port, '/.tether/../ws')).reply, /^HTTP\/1\.1 400 /);
  assert.equal(requests.length, 0);
});

test('relays a declined upstream WebSocket response and reports an offline server', async t => {
  const upstream = await serveBrowser(t, [], (req, socket) => {
    socket.end('HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\nwait');
  });
  const dev = await serveMiddleware(t, { target: upstream.url });
  const upgrade = () => rawUpgrade(t, dev.port, '/.tether/ws', { headers: [`Origin: ${dev.url}`] });
  const denied = await upgrade();
  assert.match(denied.reply, /^HTTP\/1\.1 503 /);
  assert.equal((await denied.read(4)).toString(), 'wait');

  await new Promise(resolve => upstream.server.close(resolve));
  const response = await http(dev.port, '/.tether/');
  assert.equal(response.status, 502);
  assert.equal(response.headers['cache-control'], 'no-store');
  assert.ok(JSON.parse(response.body).error.includes(`not reachable at ${upstream.url}`));
  const offline = await upgrade();
  assert.match(offline.reply, /^HTTP\/1\.1 502 /);
  const length = Number(/Content-Length: (\d+)/i.exec(offline.reply)[1]);
  assert.ok(JSON.parse((await offline.read(length)).toString()).error.includes(upstream.url));
});

test('reloads only the configured Metro loopback endpoint with a fresh POST', async t => {
  const calls = [];
  const metro = await serve(t, async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    calls.push({ method: req.method, path: req.url, headers: req.headers, body });
    res.end('reloaded');
  });
  const requests = [];
  const upstream = await serveBrowser(t, requests);
  const dev = await serveMiddleware(t, { target: upstream.url, metroUrl: metro.url });
  const path = '/.tether/metro/reload';
  const wrongMethod = await http(dev.port, path);
  assert.equal(wrongMethod.status, 405);
  assert.equal(wrongMethod.headers.allow, 'POST');
  assert.equal((await http(dev.port, path, { method: 'POST', headers: { Origin: 'https://example.com' } })).status, 403);
  assert.equal((await http(dev.port, path, { method: 'POST', headers: { 'Sec-Fetch-Site': 'cross-site' } })).status, 403);
  assert.equal(calls.length, 0);

  const good = await http(dev.port, `${path}?ignored=1`, {
    method: 'POST', headers: { Origin: dev.url, Cookie: 'dev=test', 'Sec-Fetch-Site': 'same-origin' }, body: 'ignored',
  });
  assert.equal(good.status, 200);
  assert.equal(good.body, 'reloaded');
  assert.equal(good.headers['cache-control'], 'no-store');
  assert.equal(calls.length, 1);
  assert.equal(calls[0].path, '/reload');
  assert.equal(calls[0].method, 'POST');
  assert.equal(calls[0].body, '');
  assert.equal(calls[0].headers.cookie, undefined);
  assert.equal(calls[0].headers.origin, undefined);
  assert.equal(requests.length, 0);

  const disabled = await serveMiddleware(t, { target: upstream.url });
  assert.equal((await http(disabled.port, path, { method: 'POST' })).body, 'upstream missing');
  await new Promise(resolve => metro.server.close(resolve));
  const unavailable = await http(dev.port, path, { method: 'POST' });
  assert.equal(unavailable.status, 502);
  assert.match(JSON.parse(unavailable.body).error, /Metro is not reachable/);
});

test('validates configurable paths and upstreams at creation', () => {
  assert.equal(typeof tetherMiddleware(), 'function');
  for (const basePath of ['preview', '//example.com', '/preview/../app', '/preview?foo=bar', '/foo/%2f/bar']) {
    assert.throws(() => tetherMiddleware({ basePath }), TypeError);
  }
  for (const target of ['ftp://127.0.0.1', 'http://test@127.0.0.1', 'http://localhost/assets', 'http://localhost?x=y']) {
    assert.throws(() => tetherMiddleware({ target }), TypeError);
  }
  for (const metroUrl of ['http://example.com', 'http://192.0.2.4', 'http://127.0.0.1/reload', 'http://[::]']) {
    assert.throws(() => tetherMiddleware({ metroUrl }), TypeError);
  }
});

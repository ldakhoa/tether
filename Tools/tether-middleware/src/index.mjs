import { request as requestHttp, STATUS_CODES } from 'node:http';
import { request as requestHttps } from 'node:https';

const defaultTarget = 'http://127.0.0.1:48632';
const upstreamTimeout = 10_000;
const hopHeaders = [
  'connection', 'keep-alive', 'proxy-authenticate', 'proxy-authorization', 'proxy-connection',
  'te', 'trailer', 'transfer-encoding', 'upgrade',
];
const changedBodyHeaders = ['content-length', 'content-encoding', 'etag', 'last-modified', 'accept-ranges'];

function isSafePath(path) {
  if (path.includes('//') || /[\\#\x00-\x20\x7f]|%(?:2f|5c|25)/i.test(path)) return false;
  try {
    const decoded = decodeURIComponent(path);
    return !/[\x00-\x1f\x7f]/.test(decoded) && !decoded.split('/').some(part => part === '.' || part === '..');
  } catch {
    return false;
  }
}

function mountPath(value) {
  if (!/^\/[\w.~!$+,;=:@%/-]*$/.test(value) || value.startsWith('//')) {
    throw new TypeError('basePath must be a URL pathname with special characters percent-encoded');
  }
  const path = value.replace(/\/+$/, '');
  if (!isSafePath(path)) throw new TypeError('basePath contains an unsafe path segment');
  return path;
}

function readUpstream(value, option) {
  // Only an origin is configurable. All paths are supplied by the middleware.
  if (!/^https?:\/\/[^/?#\\\s]+\/?$/i.test(value)) throw new TypeError(`${option} must be an HTTP(S) origin`);
  const url = new URL(value);
  if (url.username || url.password || url.port === '0') throw new TypeError(`${option} must be an HTTP(S) origin`);
  return url;
}

function singleHeader(req, name) {
  const values = req.headersDistinct[name];
  return values?.length === 1 ? values[0] : undefined;
}

function parseAuthority(value, protocol) {
  if (!value || !/^(?:[a-z0-9.-]+|\[[a-f0-9:.]+\])(?::[0-9]+)?$/i.test(value)) return undefined;
  try {
    const url = new URL(`${protocol}://${value}`);
    return url.port === '0' ? undefined : url;
  } catch {
    return undefined;
  }
}

function publicAddress(req) {
  const forwardedProto = singleHeader(req, 'x-forwarded-proto')?.toLowerCase();
  const protocol = req.socket.encrypted || forwardedProto === 'https' ? 'https' : 'http';
  return parseAuthority(singleHeader(req, 'host'), protocol);
}

function isSameOrigin(req) {
  const origin = singleHeader(req, 'origin');
  const match = /^(https?):\/\/(.+)$/i.exec(origin ?? '');
  const address = match && parseAuthority(match[2], match[1].toLowerCase());
  return Boolean(address && address.origin === publicAddress(req)?.origin);
}

function relayHeaders(headers) {
  const nominated = headers.connection?.toLowerCase().split(',').map(value => value.trim()) ?? [];
  const excluded = new Set([...hopHeaders, ...nominated]);
  return Object.fromEntries(Object.entries(headers).filter(([name]) => !excluded.has(name)));
}

function requestHeaders(req, target) {
  const headers = relayHeaders(req.headers);
  for (const name of ['authorization', 'cookie', 'forwarded', 'tether-relay-token']) delete headers[name];
  for (const name of Object.keys(headers)) {
    if (name.startsWith('x-forwarded-')) delete headers[name];
  }
  headers.host = target.host;
  return headers;
}

function openRequest(target, options) {
  const request = target.protocol === 'https:' ? requestHttps : requestHttp;
  const upstream = request(target, { ...options, agent: false });
  upstream.setTimeout(upstreamTimeout, () => upstream.destroy(new Error('Upstream request timed out')));
  return upstream;
}

function errorBody(message) {
  return JSON.stringify({ error: message });
}

const errorHeaders = { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store' };

function httpError(res, status, message, headers) {
  if (res.headersSent) return res.destroy();
  res.writeHead(status, { ...errorHeaders, ...headers });
  res.end(errorBody(message));
}

function socketResponse(status, headers) {
  const lines = [`HTTP/1.1 ${status} ${STATUS_CODES[status] ?? 'Upstream Response'}`];
  for (const [name, value] of Object.entries(headers)) {
    for (const item of Array.isArray(value) ? value : [value]) lines.push(`${name}: ${item}`);
  }
  return `${lines.join('\r\n')}\r\n\r\n`;
}

function upgradeError(socket, status, message) {
  if (socket.destroyed || socket.writableEnded) return;
  const body = errorBody(message);
  const headers = { ...errorHeaders, Connection: 'close', 'Content-Length': Buffer.byteLength(body) };
  socket.end(socketResponse(status, headers) + body);
}

function rewriteKind(path) {
  if (path === '/' || path === '/index.html') return 'html';
  if (path.startsWith('/assets/') && /\.m?js$/.test(path)) return 'js';
  if (path.startsWith('/assets/') && path.endsWith('.css')) return 'css';
  return undefined;
}

function mountedContent(text, kind, base) {
  if (kind === 'html') {
    return text.replace(/(\b(?:src|href)\s*=\s*["'])\/assets\//gi, (_, prefix) => `${prefix}${base}/assets/`);
  }
  const assets = text.replace(/(["'`(])\/assets\//g, (_, prefix) => `${prefix}${base}/assets/`);
  if (kind === 'css') return assets;
  // The browser client makes these URLs even though its built assets live in the same folder.
  return assets
    .replace(/(["'`])(\/(?:config\.json|ws))\1/g, (_, quote, path) => `${quote}${base}${path}${quote}`)
    .replace(/(\$\{[^{}]+\})\/ws(?=`)/g, (_, expression) => `${expression}${base}/ws`);
}

function mountedPolicy(policy, address, target) {
  if (!policy || !address || address.hostname.startsWith('[')) return policy;
  const clientSocket = `${address.protocol === 'https:' ? 'wss' : 'ws'}://${address.host}`;
  return policy.replace(/(\bconnect-src\s+)([^;]+)/gi, (_, directive, sources) => {
    const upstreamSockets = [`ws://${target.host}`, `wss://${target.host}`];
    const current = sources.trim().split(/\s+/).filter(source => !upstreamSockets.includes(source));
    return directive + [...new Set([...current, clientSocket])].join(' ');
  });
}

async function sendMountedResponse(res, response, headers, method, kind, base) {
  for (const name of changedBodyHeaders) delete headers[name];
  let body;
  if (method !== 'HEAD') {
    const chunks = [];
    for await (const chunk of response) chunks.push(chunk);
    body = Buffer.from(mountedContent(Buffer.concat(chunks).toString('utf8'), kind, base));
    headers['content-length'] = body.length;
  } else {
    response.resume();
  }
  res.writeHead(response.statusCode, headers);
  res.end(body);
}

function proxyHttp(req, res, route, target, base, notReachable) {
  const headers = requestHeaders(req, target);
  const kind = base && rewriteKind(route.path);
  if (kind) {
    headers['accept-encoding'] = 'identity';
    for (const name of ['if-none-match', 'if-modified-since', 'if-range', 'range']) delete headers[name];
  }
  const fail = () => httpError(res, 502, notReachable);
  const upstream = openRequest(target, { method: req.method, path: route.path + route.query, headers });
  upstream.on('error', fail);
  upstream.on('response', response => {
    const replyHeaders = relayHeaders(response.headers);
    const policy = mountedPolicy(replyHeaders['content-security-policy'], publicAddress(req), target);
    if (policy) replyHeaders['content-security-policy'] = policy;
    if (kind && response.statusCode === 200) {
      if (replyHeaders['content-encoding'] && replyHeaders['content-encoding'] !== 'identity') {
        response.destroy();
        return httpError(res, 502, 'Tether returned an encoded response for a preview file that must be rewritten.');
      }
      return sendMountedResponse(res, response, replyHeaders, req.method, kind, base).catch(fail);
    }
    response.on('error', () => res.destroy());
    res.writeHead(response.statusCode, replyHeaders);
    response.pipe(res);
  });
  res.once('close', () => upstream.destroy());
  req.on('error', () => upstream.destroy());
  req.pipe(upstream);
}

function reloadMetro(req, res, metro) {
  if (req.method !== 'POST') return httpError(res, 405, 'Use POST to reload Metro.', { Allow: 'POST' });
  const site = req.headers['sec-fetch-site'];
  if ((site && site !== 'same-origin' && site !== 'none') || (req.headers.origin !== undefined && !isSameOrigin(req))) {
    return httpError(res, 403, 'Metro reload requires a same-origin request.');
  }

  const upstream = openRequest(metro, {
    hostname: metro.hostname === 'localhost' ? '127.0.0.1' : metro.hostname.replace(/^\[|\]$/g, ''),
    method: 'POST',
    path: '/reload',
    headers: { host: metro.host, 'content-length': 0 },
  });
  upstream.on('error', () => httpError(res, 502, `Metro is not reachable at ${metro.origin}.`));
  upstream.on('response', response => {
    const headers = relayHeaders(response.headers);
    delete headers.location;
    delete headers['set-cookie'];
    response.on('error', () => res.destroy());
    res.writeHead(response.statusCode, { ...headers, 'cache-control': 'no-store' });
    response.pipe(res);
  });
  res.once('close', () => upstream.destroy());
  req.resume();
  upstream.end();
}

function proxyUpgrade(req, socket, head, query, target, notReachable) {
  const headers = {
    ...requestHeaders(req, target),
    connection: 'Upgrade',
    upgrade: 'websocket',
    origin: target.origin,
  };
  delete headers['content-length'];
  const upstream = openRequest(target, { method: 'GET', path: `/ws${query}`, headers });
  let peer;
  socket.once('close', () => {
    upstream.destroy();
    peer?.destroy();
  });
  upstream.on('error', () => upgradeError(socket, 502, notReachable));
  upstream.on('response', response => {
    response.on('error', () => socket.destroy());
    socket.write(socketResponse(response.statusCode, { ...relayHeaders(response.headers), Connection: 'close' }), 'latin1');
    response.pipe(socket);
  });
  upstream.on('upgrade', (response, upgraded, upstreamHead) => {
    peer = upgraded;
    if (socket.destroyed || socket.writableEnded) return peer.destroy();
    if (response.headers.upgrade?.toLowerCase() !== 'websocket') {
      peer.destroy();
      return upgradeError(socket, 502, 'Tether did not accept the WebSocket upgrade.');
    }
    peer.setTimeout(0);
    peer.on('error', () => socket.destroy());
    peer.once('close', () => socket.end());
    socket.write(socketResponse(101, { ...relayHeaders(response.headers), Connection: 'Upgrade', Upgrade: 'websocket' }), 'latin1');
    if (upstreamHead.length) socket.write(upstreamHead);
    if (head.length) peer.write(head);
    socket.pipe(peer).pipe(socket);
  });
  upstream.end();
}

export function tetherMiddleware({ basePath = '/.tether', target = defaultTarget, metroUrl } = {}) {
  const base = mountPath(basePath);
  const tether = readUpstream(target, 'target');
  const metro = metroUrl === undefined ? undefined : readUpstream(metroUrl, 'metroUrl');
  if (metro && !['localhost', '127.0.0.1', '[::1]'].includes(metro.hostname)) {
    throw new TypeError('metroUrl must use a loopback host (localhost, 127.0.0.1, or [::1])');
  }
  const notReachable = `Tether's browser server is not reachable at ${tether.origin}. Enable browser access in Tether and check the target port.`;

  function withinMount(path) {
    return path === base || path.startsWith(`${base}/`);
  }

  function routeFor(url = '') {
    // Read the raw request target before any URL parser can remove dot segments.
    const boundary = url.search(/[?#]/);
    const path = boundary === -1 ? url : url.slice(0, boundary);
    if (!path || (!withinMount(path) && !withinMount(path.replace(/%2f|%5c|\\/gi, '/')))) return undefined;
    if (!isSafePath(path) || url.includes('#')) return { unsafe: true };
    return { path: path.slice(base.length) || '/', query: boundary === -1 ? '' : url.slice(boundary), bare: path === base };
  }

  function middleware(req, res, next) {
    const route = routeFor(req.url);
    if (!route) return next();
    if (route.unsafe) return httpError(res, 400, 'Invalid Tether request path.');
    if (metro && route.path === '/metro/reload') return reloadMetro(req, res, metro);
    if (req.method === 'GET' && route.bare) {
      res.writeHead(308, { Location: `${base}/${route.query}` });
      return res.end();
    }
    if (!['GET', 'HEAD', 'POST'].includes(req.method)) {
      return httpError(res, 405, 'Unsupported Tether request method.', { Allow: 'GET, HEAD, POST' });
    }
    proxyHttp(req, res, route, tether, base, notReachable);
  }

  middleware.handleUpgrade = (req, socket, head) => {
    const route = routeFor(req.url);
    if (!route) return false;
    socket.on('error', () => socket.destroy());
    if (route.unsafe) {
      upgradeError(socket, 400, 'Invalid Tether request path.');
    } else if (route.path !== '/ws') {
      upgradeError(socket, 404, 'No WebSocket endpoint at this Tether path.');
    } else if (req.method !== 'GET' || singleHeader(req, 'upgrade')?.toLowerCase() !== 'websocket' ||
               req.headers['transfer-encoding'] || (req.headers['content-length'] && req.headers['content-length'] !== '0')) {
      upgradeError(socket, 400, 'Invalid WebSocket upgrade.');
    } else if (!isSameOrigin(req)) {
      upgradeError(socket, 403, 'Tether WebSocket upgrades require a same-origin request.');
    } else {
      proxyUpgrade(req, socket, head, route.query, tether, notReachable);
    }
    return true;
  };

  return middleware;
}

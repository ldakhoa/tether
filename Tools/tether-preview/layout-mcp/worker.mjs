import { createMcpHandler } from 'agents/mcp/server';
import { server } from './server.mjs';

const limit = 32 * 1024;
const handle = createMcpHandler(server, {
  route: '/mcp',
  responseMode: 'json',
  corsOptions: false,
  maxRequestBodySize: limit,
  allowedHostnames: ['127.0.0.1', 'localhost', 'tethercli.space'],
  allowedOriginHostnames: ['127.0.0.1', 'localhost', 'tethercli.space'],
  onerror: () => {}, // No request or exception data in application logs.
});

export async function serveLayout(request, env, ctx) {
  const url = new URL(request.url);
  if (url.pathname !== '/mcp' || url.search) return new Response('Not found', { status: 404 });
  const origin = request.headers.get('Origin');
  if (origin !== null && origin !== url.origin) return new Response('Forbidden', { status: 403 });
  if (request.method !== 'POST') return new Response(null, { status: 405, headers: { Allow: 'POST' } });
  if (request.headers.has('Content-Encoding')) return new Response(null, { status: 415 });
  const type = request.headers.get('Content-Type')?.split(';')[0].trim().toLowerCase();
  if (type !== 'application/json') return new Response('Use application/json', { status: 415 });
  if (Number(request.headers.get('Content-Length')) > limit) return new Response(null, { status: 413 });
  // Bound chunked inputs too, including protocol versions using compatibility transport.
  if (!request.headers.has('Content-Length') && request.body) {
    const reader = request.body.getReader();
    const bytes = new Uint8Array(limit);
    let used = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value.byteLength > limit - used) {
        await reader.cancel();
        return new Response(null, { status: 413 });
      }
      bytes.set(value, used);
      used += value.byteLength;
    }
    request = new Request(url, { method: 'POST', headers: request.headers, body: bytes.subarray(0, used) });
  }
  const response = await handle(request, env, ctx);
  const headers = new Headers(response.headers);
  headers.set('Cache-Control', 'no-store');
  return new Response(response.body, { status: response.status, headers });
}
export default { fetch: serveLayout };

# Tether middleware

Mount Tether’s running browser preview on a Node development server. The middleware
uses Node’s built-in modules and runs on Node `^20.19.0 || >=22.12.0`.

Start Tether’s browser host either standalone (without `Tether.app`) or from the Mac app:

- **Standalone (no `Tether.app`)**: build once with `make standalone`, then run `tether serve` (or
  `tether-daemon --web --pair`). The browser server listens on `http://127.0.0.1:48632` by default
  (or pass `--port <port>` and set `target` below to match).
- **Mac app**: turn on remote control in **Tether → Settings → Remote** and check that
  **Open in Browser** is available.

Install the package from the Tether checkout into your dev-server project, using the path to your
checkout.

```sh
npm install ../tether/Tools/tether-middleware
```

Open `http://localhost:<dev-port>/.tether/` and pair from that address. Browser
pairings are stored per origin, so the dev server uses its own pairing when its
origin differs from Tether’s direct address. Use `localhost` or HTTPS for video.

## Options

| Option | Default | Behavior |
| --- | --- | --- |
| `basePath` | `/.tether` | The URL pathname of the preview. Trailing slashes are trimmed and `/` mounts at the root. Percent-encode special characters. |
| `target` | `http://127.0.0.1:48632` | The browser server’s HTTP(S) origin. Development builds use port `48632` and release builds use `48631`. Set this to the origin shown in Tether. |
| `metroUrl` | Disabled | Optional HTTP(S) origin of a Metro server that exposes `/reload`. Use `127.0.0.1`, `localhost` (connects over IPv4), or `[::1]`. |

The middleware redirects a bare mount URL to the trailing slash and passes the
page through unchanged: every address in the page is relative to the page, so its
assets, configuration, and WebSocket stay under the mount. The preview retains
Tether’s Content Security Policy, including its restriction on framing; only its
`connect-src` WebSocket source changes, to the dev server’s own address. If Tether
is offline, matching requests return a JSON `502` with the configured origin.

Register the HTTP middleware at the development server’s root so it receives the
full pathname. Attach `handleUpgrade` to the underlying HTTP server. It returns
`true` when it owns the upgrade socket and `false` when the surrounding server
should continue handling the upgrade.

Keep the dev server on a trusted network and restrict the hostnames it accepts.
The middleware checks the client’s WebSocket `Origin` against its `Host` and
scheme before sending the handshake to Tether. If you terminate TLS at a reverse
proxy, preserve the external `Host`, strip incoming `X-Forwarded-Proto`, and set
`X-Forwarded-Proto: https` on the forwarded requests and upgrades.

## Express or Connect

Use `express()` as shown, or import `connect` and use `connect()`. If the server
already handles upgrades, call `handleUpgrade` from its existing dispatcher and
continue that dispatcher only when it returns `false`.

```js
import { createServer } from 'node:http';
import express from 'express';
import { tetherMiddleware } from 'tether-middleware';

const app = express();
const preview = tetherMiddleware();
const hosts = new Set(['localhost:3000', '127.0.0.1:3000']);

app.use((req, res, next) => {
  if (hosts.has(req.headers.host)) return next();
  res.writeHead(403).end();
});
app.use(preview);
// Add app routes here.

const server = createServer(app);
server.on('upgrade', (req, socket, head) => {
  if (!hosts.has(req.headers.host) || !preview.handleUpgrade(req, socket, head)) {
    socket.destroy();
  }
});
server.listen(3000, '127.0.0.1');
```

## Vite

Add this plugin in `vite.config.js` and open `/.tether/` on the Vite server.
Vite’s HMR upgrade handler continues to receive its own paths.

```js
import { defineConfig } from 'vite';
import { tetherMiddleware } from 'tether-middleware';

export default defineConfig({
  plugins: [{
    name: 'tether-preview',
    configureServer({ middlewares, httpServer }) {
      const preview = tetherMiddleware();
      middlewares.use(preview);
      httpServer?.on('upgrade', preview.handleUpgrade);
    },
  }],
});
```

If you provide Vite with a parent HTTP server through middleware mode, register
the upgrade handler on that parent server.

## Expo or Metro

In `metro.config.js`, wrap `server.enhanceMiddleware`. It receives Metro’s request
handler, while the Node server that handles upgrades is available from the first
HTTP request’s socket. The dispatcher below gives Tether first refusal and calls
Metro’s original upgrade listeners for its own endpoints, including Fast Refresh.
Open `/.tether/` on Metro’s port to load the page and register the dispatcher.

```js
const { getDefaultConfig } = require('expo/metro-config');
const { tetherMiddleware } = require('tether-middleware');

const config = getDefaultConfig(__dirname);
const preview = tetherMiddleware();
const previousEnhancer = config.server.enhanceMiddleware;
const configuredServers = new WeakSet();

config.server.enhanceMiddleware = (middleware, metroServer) => {
  const downstream = previousEnhancer?.call(config.server, middleware, metroServer) ?? middleware;
  return (req, res, next) => {
    const server = req.socket.server;
    if (server && !configuredServers.has(server)) {
      const listeners = server.rawListeners('upgrade');
      for (const listener of listeners) server.removeListener('upgrade', listener);
      server.on('upgrade', function (upgradeReq, socket, head) {
        if (preview.handleUpgrade(upgradeReq, socket, head)) return;
        if (listeners.length === 0) return socket.destroy();
        for (const listener of listeners) listener.call(this, upgradeReq, socket, head);
      });
      configuredServers.add(server);
    }
    preview(req, res, () => downstream(req, res, next));
  };
};

module.exports = config;
```

In a Metro project without Expo, use the project’s existing `getDefaultConfig`
import and add the same enhancer to its config. If you own the main HTTP and
upgrade dispatchers, you can wire `preview` and `preview.handleUpgrade` there
directly.

To enable reload on a dev server with a Metro `/reload` route, pass
`metroUrl: 'http://127.0.0.1:8081'` when creating the middleware. Then send a
same-origin `POST` to `/.tether/metro/reload`, for example with
`fetch('/.tether/metro/reload', { method: 'POST' })`. The middleware sends a fresh
`POST /reload` to Metro without the client’s headers, query, or body.

## Tests

Run from the root of the Tether checkout.

```sh
Scripts/heavy.sh node --test 'Tools/tether-middleware/test/*.test.mjs'
```

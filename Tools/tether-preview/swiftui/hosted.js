// Lets Tether's preview page run from a folder of files, where nothing answers at the addresses its
// own server has. Each simulator's app runs in a frame of this page, out of sight, and answers the
// screen commands that render.py answers on a server. Runs before the page's script.
{
  const source = JSON.parse(document.getElementById('source').textContent);
  const screens = new Map();

  function open(id) {
    const frame = document.createElement('iframe');
    const screen = { frame, state: 'loading', message: 'Loading ' + source.name + '…', settings: null };
    frame.sandbox = 'allow-scripts';
    frame.title = source.name;
    frame.inert = true;
    frame.tabIndex = -1;
    frame.setAttribute('aria-hidden', 'true');
    // In view, or the browser stops its animation frames.
    frame.style.cssText = 'position:fixed;left:0;top:0;border:0;opacity:0;pointer-events:none;z-index:-1';
    frame.src = 'app.html?screen';
    screens.set(id, screen);
    document.body.append(frame);
    return screen;
  }

  addEventListener('message', ({ source: sender, data }) => {
    const screen = [...screens.values()].find(item => item.frame.contentWindow === sender);
    if (!screen || data?.type !== 'tether:app') return;
    screen.state = data.failed ? 'failed' : 'running';
    if (data.failed) screen.message = 'The app stopped. ' + String(data.failed).slice(0, 200);
    else if (screen.settings) send(screen, screen.settings);
  });

  function send(screen, command) {
    return new Promise((resolve, reject) => {
      const { port1, port2 } = new MessageChannel();
      const timer = setTimeout(() => { port1.close(); reject(new Error('The app did not answer.')); }, 20000);
      port1.onmessage = ({ data }) => {
        clearTimeout(timer);
        port1.close();
        if (data.error) reject(new Error(data.error));
        else resolve(data.result);
      };
      screen.frame.contentWindow.postMessage({ type: 'tether:screen', command }, '*', [port2]);
    });
  }

  function notice(text, { width, height }, type) {
    const canvas = document.createElement('canvas');
    Object.assign(canvas, { width, height });
    const context = canvas.getContext('2d');
    context.fillStyle = '#19191b';
    context.fillRect(0, 0, width, height);
    context.fillStyle = 'white';
    context.textAlign = 'center';
    context.font = '16px system-ui';
    context.fillText(text, width / 2, height / 2, width - 48);
    return new Promise(done => canvas.toBlob(done, type));
  }

  async function answer(command) {
    // A request without a screen, such as a tab's watch, is for a server.
    if (command.build !== source.build || !command.screen) return null;
    if (command.action === 'close') {
      screens.get(command.screen)?.frame.remove();
      screens.delete(command.screen);
      return new Blob([]);
    }
    const screen = screens.get(command.screen) ?? open(command.screen);
    Object.assign(screen.frame.style, { width: command.width + 'px', height: command.height + 'px' });
    if (command.action === 'settings') screen.settings = command;
    if (screen.state === 'running') return send(screen, command);
    if (command.action === 'frame') return notice(screen.message, command, 'image/jpeg');
    if (command.action === 'screenshot') return notice(screen.message, command, 'image/png');
    if (command.action === 'elements') throw new Error(screen.message);
    return new Blob([]);
  }

  const request = window.fetch.bind(window);
  window.fetch = async (input, options) => {
    if (input === '/preview.json') return Response.json(source);
    if (input !== '/screen') return request(input, options);
    try {
      const result = await answer(JSON.parse(options.body));
      return result ? new Response(result, { headers: { 'Content-Type': result.type || 'text/plain' } })
        : new Response(null, { status: 400 });
    } catch {
      return new Response(null, { status: 503 });
    }
  };

  const setAttribute = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (name, value) {
    setAttribute.call(this, name, this.tagName === 'A' && name === 'href' && value === '/licenses.txt' ? 'licenses.txt' : value);
  };
}

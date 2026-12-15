// Optional walkthrough of the demo build. The real transport never imports this module.
import type { DemoHost } from './host.ts';
import { placeOf } from './lakeside.ts';
import { DUO_ID, IPHONE_ID, PIXEL_ID } from './screens.ts';
import './tour.css';

const chapters = [
  ['Fold', 'Follow Lakeside from the inner display to the cover and back through five hinge positions.'],
  ['Find a button', 'Check the accessibility tree for a visible button named Reserve.'],
  ['Trace a booking', 'Watch the Network panel as Lakeside books the cabin. Open POST /bookings to see the response.'],
  ['Android', 'Toggle Wi-Fi on Pixel 9. The demo remembers the setting and keeps its simulated connection.'],
  ['Agent', 'Watch a scripted agent book the cabin on iPhone 17. Each tool call appears in the Agent panel.'],
] as const;

const intro = 'Try three simulated devices. Play the tour or choose a chapter.';
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Wait for the real control or response, including slow model loads on a first visit. */
async function until<T>(signal: AbortSignal, find: () => T, timeout = 8000): Promise<NonNullable<T>> {
  const limit = performance.now() + timeout;
  while (performance.now() < limit) {
    signal.throwIfAborted();
    const value = find();
    if (value) return value;
    await sleep(60);
  }
  throw new Error('Tour control unavailable');
}

function focusCard(element?: HTMLElement) {
  document.querySelector('.tour-focus')?.classList.remove('tour-focus');
  if (!element) return;
  element.classList.add('tour-focus');
  element.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
}

function setField(field: HTMLInputElement, value: string) {
  // Use the native setter before notifying the controlled input.
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(field, value);
  field.dispatchEvent(new Event('input', { bubbles: true }));
}

async function chapter(host: DemoHost, signal: AbortSignal, index: number, say: (text: string) => void) {
  const delay = async (ms: number) => { await sleep(ms); signal.throwIfAborted(); };
  const button = (name: string, scope: ParentNode = document) =>
    until(signal, () => Array.from(scope.querySelectorAll<HTMLButtonElement>('button:not([role=combobox]):enabled'))
      .find((node) => node.textContent?.trim() === name));
  const show = async (id: string, tab: string) => {
    const row = await until(signal, () => document.querySelector<HTMLButtonElement>(`[data-device-id="${id}"]`));
    if (row.getAttribute('aria-current') !== 'true') row.click();
    await until(signal, () => row.getAttribute('aria-current') === 'true');
    document.querySelector<HTMLButtonElement>('[aria-label="Show Inspector"]')?.click();
    const target = await until(signal, () => document.getElementById(`tab-${tab}`));
    target.click();
    await until(signal, () => target.getAttribute('aria-selected') === 'true');
    await delay(260);
  };
  const card = async (name: string) => {
    const box = await until(signal, () => document.getElementById('settings-' + name)?.closest('section'));
    const toggle = box.querySelector('button')!;
    if (toggle.getAttribute('aria-expanded') !== 'true') toggle.click();
    await delay(350);
    focusCard(box);
    await delay(420);
    return box;
  };

  focusCard();
  say(chapters[index][1]);
  const duo = host.device(DUO_ID)!;
  if (index <= 2 && duo.app.state.screen !== 'listing') duo.app.relaunch();
  switch (index) {
    case 0: {
      await show(DUO_ID, 'settings');
      const box = await card('fold_timeline');
      (await button('Close and Open', box)).click();
      await delay(200);
      await until(signal, () => !box.querySelector('button:disabled') && box.querySelector('[role=status]'), 20000);
      await delay(1350);
      break;
    }
    case 1: {
      await show(DUO_ID, 'accessibility');
      (await button('Elements', document.getElementById('tools')!)).click();
      const input = await until(signal, () => document.querySelector<HTMLInputElement>('#tools input[aria-label="Element"]'));
      const form = input.form!;
      setField(input, 'Reserve');
      await delay(280);
      setField(form.querySelector<HTMLInputElement>('[aria-label="Role (optional)"]')!, 'Button');
      focusCard(form);
      await delay(630);
      form.requestSubmit();
      await until(signal, () => form.querySelector('[role=status],[role=alert]'));
      focusCard(form);
      await delay(3150);
      break;
    }
    case 2: {
      await show(DUO_ID, 'network');
      await delay(740);
      const [x, y, width, height] = placeOf(duo.layout(), duo.app.state, 'reserve')!;
      duo.tapAt(x + width / 2, y + height / 2);
      const request = await until(signal, () =>
        document.querySelector<HTMLButtonElement>('#tools button[data-request-id][title*="/bookings"]'));
      await delay(1150);
      request.click();
      await delay(900);
      const body = Array.from(document.querySelectorAll('#tools h4')).find((node) => node.textContent === 'Body');
      body?.scrollIntoView({ block: 'start' });
      if (duo.app.state.screen === 'booked') say('201 Created. The response confirms a $384 booking for two guests.');
      await delay(2650);
      break;
    }
    case 3: {
      await show(PIXEL_ID, 'settings');
      const box = await card('set_radio');
      for (const mode of ['off', 'on']) {
        (await until(signal, () => box.querySelector<HTMLButtonElement>(`[aria-label="Turn Wi-Fi ${mode}"]:enabled`))).click();
        await delay(180);
        focusCard(box);
        await delay(1490);
      }
      break;
    }
    case 4:
      await show(IPHONE_ID, 'agent');
      if (host.agent.enabled) {
        host.iphone.app.relaunch();
        host.agent.resume();
      } else {
        say('Reduced motion is on. The scripted agent is paused. Try booking the cabin yourself.');
      }
      await delay(5800);
      break;
  }
}

export function installTour(host: DemoHost) {
  const header = document.createElement('header');
  header.id = 'tour';
  header.innerHTML = `<div class="tour-bar">
    <div class="tour-brand">Tether <span>Simulated demo</span></div>
    <nav aria-label="Demo chapters"></nav>
    <div class="tour-actions"><button aria-label="Reset tour" title="Reset demo devices">↺</button><button>Play tour</button></div>
  </div><p role="status"></p>`;
  const buttons = chapters.map(([name], index) => {
    const button = document.createElement('button');
    button.textContent = name;
    button.onclick = () => void run(index, false);
    header.querySelector('nav')!.append(button);
    return button;
  });
  const [reset, play] = header.querySelectorAll<HTMLButtonElement>('.tour-actions button');
  const say = (message: string) => { header.querySelector('p')!.textContent = message; };
  let active: AbortController | undefined;
  const stop = () => {
    active?.abort();
    active = undefined;
    focusCard();
    buttons.forEach((item) => item.removeAttribute('aria-current'));
    play.textContent = 'Play tour';
  };
  async function run(index: number, all: boolean) {
    stop();
    const controller = new AbortController();
    active = controller;
    play.textContent = all ? 'Stop tour' : 'Play tour';
    try {
      for (let i = index; i < chapters.length; i++) {
        buttons.forEach((item, n) => item.setAttribute('aria-current', String(n === i)));
        await chapter(host, controller.signal, i, say);
        controller.signal.throwIfAborted();
        if (!all) return;
      }
      stop();
      play.textContent = 'Replay';
      say('Your turn. Explore any device or choose a chapter. All changes stay in the demo.');
    } catch {
      if (controller.signal.aborted) return;
      stop();
      say('Reset the tour to restore the original devices and try again.');
    }
  }
  function takeOver(event: Event) {
    if (!active || !event.isTrusted || header.contains(event.target as Node)) return;
    stop();
    say('You have control. Choose a chapter to return to the tour.');
  }
  document.addEventListener('pointerdown', takeOver, true);
  document.addEventListener('keydown', takeOver, true);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden && active) { stop(); say(intro); }
  });
  reset.onclick = () => location.reload();
  play.onclick = () => {
    if (play.textContent === 'Stop tour') { stop(); say(intro); }
    else void run(0, true);
  };
  say(intro);
  document.body.prepend(header);
}

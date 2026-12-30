// The device around the app: its size, orientation and fold. Changing any of them resizes the
// running app and keeps its state, as on a device.
const PHONE = { width: 402, height: 874 };
const TABLET = { width: 820, height: 1180 };
const COVER = { width: 466, height: 678 };
const INNER = { width: 669, height: 951 };

// On a phone the app fills the page: a drawn iPhone would only make it smaller. `width` is the page's.
export function readLayout(search, width = Infinity) {
  const params = new URLSearchParams(search);
  const device = params.get('device') ?? (width < 500 ? 'window' : 'phone');
  return {
    device: ['phone', 'tablet', 'foldable', 'window'].includes(device) ? device : 'phone',
    landscape: (params.get('orientation') ?? '').startsWith('landscape'),
    folded: device === 'foldable' && params.get('fold') === 'folded',
  };
}

export function writeLayout({ device, landscape, folded }) {
  if (device === 'window') return '?device=window';
  const params = new URLSearchParams({ device, orientation: landscape ? 'landscapeLeft' : 'portrait' });
  if (device === 'foldable') params.set('fold', folded ? 'folded' : 'open');
  return '?' + params;
}

export function screenSize({ device, landscape, folded }) {
  const size = device === 'tablet' ? TABLET : device === 'phone' ? PHONE : folded ? COVER : INNER;
  return landscape ? { width: size.height, height: size.width } : size;
}

// A foldable is wide when open and upright when folded, as in Tether's own window.
export function choose(device) {
  return { device, landscape: device === 'foldable', folded: false };
}

export function toggleFold({ device, folded }) {
  return { device, landscape: folded, folded: !folded };
}

// Never larger than life, and never so small that nothing can be tapped.
export function fitScale(size, space) {
  return Math.max(0.2, Math.min(1, space.width / size.width, space.height / size.height));
}

// Tether draws the device and its controls around a bare page, which holds nothing but the app.
export function isBare(search) {
  return new URLSearchParams(search).has('bare');
}

export function startViewer() {
  if (isBare(location.search)) {
    document.body.dataset.bare = '';
    return;
  }
  let layout = readLayout(location.search, innerWidth);
  const find = id => document.getElementById(id);
  const stage = find('stage'), body = find('device'), screen = find('app');

  function draw() {
    const full = layout.device === 'window';
    const size = full ? { width: stage.clientWidth, height: stage.clientHeight } : screenSize(layout);
    const bezel = full ? -16 : 24;
    const scale = fitScale({ width: size.width + bezel, height: size.height + bezel },
      { width: stage.clientWidth - 16, height: stage.clientHeight - 16 });
    Object.assign(screen.style, { width: size.width + 'px', height: size.height + 'px' });
    body.style.transform = `translate(-50%, -50%) scale(${scale})`;
    body.dataset.device = layout.device;
    find('model').value = layout.device;
    find('rotate').hidden = full;
    find('fold').hidden = layout.device !== 'foldable';
    find('fold').textContent = layout.folded ? 'Unfold' : 'Fold';
  }

  // Tether names the display in its title and reviews, and starts the next launch with it.
  function report(reload) {
    parent.postMessage({ type: 'swift-preview:device', reload, layout: writeLayout(layout) }, '*');
  }

  function change(next) {
    layout = next;
    draw();
    report(false);
  }

  find('model').addEventListener('change', event => change(choose(event.target.value)));
  find('rotate').addEventListener('click', () => change({ ...layout, landscape: !layout.landscape }));
  find('fold').addEventListener('click', () => change(toggleFold(layout)));
  // A sandboxed frame cannot navigate itself back to the server. The page that embeds it does.
  find('reload').addEventListener('click', () => report(true));
  new ResizeObserver(draw).observe(stage);
  draw();
  if (layout.device === 'window') report(false);
}

// Executed on the app body only. Read rendered labels and geometry, never form values,
// source, data attributes or the viewer's own controls. No mutations.
body => {
  const roles = {
    button: 'Button', link: 'Link', checkbox: 'CheckBox', switch: 'Switch',
    heading: 'Heading', textbox: 'TextField', searchbox: 'SearchField',
    radio: 'RadioButton', slider: 'Slider', combobox: 'ComboBox', tab: 'Tab',
    menuitem: 'MenuItem', img: 'Image', progressbar: 'ProgressIndicator',
  };
  const tags = { BUTTON: 'Button', A: 'Link', SELECT: 'ComboBox', TEXTAREA: 'TextField', IMG: 'Image' };
  function roleOf(el) {
    const role = roles[el.getAttribute('role')];
    if (role) return role;
    if (el.tagName === 'INPUT') {
      return ({ checkbox: 'CheckBox', radio: 'RadioButton', range: 'Slider',
        button: 'Button', submit: 'Button', reset: 'Button' })[el.type] ?? 'TextField';
    }
    if (/^H[1-6]$/.test(el.tagName)) return 'Heading';
    return tags[el.tagName] ?? 'StaticText';
  }
  const clean = text => (text ?? '').trim().replace(/\s+/g, ' ').slice(0, 240);
  function labelOf(el) {
    const labelled = el.getAttribute('aria-labelledby');
    if (labelled) {
      const name = labelled.split(/\s+/).map(id => document.getElementById(id)?.innerText).join(' ');
      if (clean(name)) return clean(name);
    }
    return clean(el.getAttribute('aria-label') || el.getAttribute('alt') || el.labels?.[0]?.innerText
      || el.innerText || el.getAttribute('placeholder') || el.getAttribute('title'));
  }
  function color(text) {
    const rgb = text.match(/^rgb\((\d+), (\d+), (\d+)\)$/);
    return rgb ? rgb.slice(1).map(Number) : null;
  }
  function background(el) {
    for (let node = el; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (style.opacity !== '1' || style.backgroundImage !== 'none') return null;
      if (style.backgroundColor !== 'rgba(0, 0, 0, 0)') return color(style.backgroundColor);
    }
    return null;
  }
  const screen = { width: innerWidth, height: innerHeight };
  const elements = [];
  let omitted = 0;
  // SwiftUIWeb paints on a canvas and lays a transparent element over each thing it drew.
  const painted = body.querySelector('canvas ~ [aria-label="SwiftUI content"]');
  const controls = 'button,input,select,textarea,a[href],[role],h1,h2,h3,h4,h5,h6';
  for (const el of body.querySelectorAll('*')) {
    if (el === painted) continue;
    if (el.closest('[hidden],[aria-hidden=true],script,style,[inert]') || el.isContentEditable) continue;
    const direct = el.matches(controls);
    if (el.parentElement?.closest(controls) && !direct) continue;
    if (!direct && !el.matches('img[alt],[aria-label]') && ![...el.childNodes].some(
      node => node.nodeType === Node.TEXT_NODE && clean(node.nodeValue))) continue;
    const bounds = el.getBoundingClientRect();
    const x = Math.max(0, bounds.left), y = Math.max(0, bounds.top);
    const width = Math.min(innerWidth, bounds.right) - x, height = Math.min(innerHeight, bounds.bottom) - y;
    if (width < 1 || height < 1) continue;
    const style = getComputedStyle(el);
    if (style.visibility !== 'visible' || style.display === 'none'
      || (style.opacity === '0' && !painted?.contains(el))) continue;
    const role = roleOf(el);
    const label = labelOf(el);
    if (role === 'StaticText' && !label) continue;
    if (elements.length >= 350) { omitted++; continue; }
    const enabled = !el.matches(':disabled,[aria-disabled=true]');
    const visibleText = clean(el.innerText);
    const value = role === 'StaticText' && visibleText && visibleText !== label ? visibleText : undefined;
    const frame = { x, y, width, height };
    const traits = role === 'Heading' ? ['header'] : role === 'Button' ? ['button'] : [];
    if (!enabled) traits.push('notEnabled');
    if (el.matches(':checked,[aria-pressed=true],[aria-checked=true],[aria-selected=true]')) traits.push('selected');
    const font = parseFloat(style.fontSize);
    const large = font >= 24 || (font >= 18.667 && Number(style.fontWeight) >= 700);
    const fg = color(style.color), bg = background(el);
    elements.push({ role, label, value, frame, traits, enabled, large, fg, bg, text: Boolean(visibleText) });
  }
  return { screen, elements, omitted };
}

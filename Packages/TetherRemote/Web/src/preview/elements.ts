import type { Rect, Size } from '../types.ts';
import type { PreviewDevice } from './device.ts';
import { source } from './live.ts';

interface Element {
  role: string;
  frame: Rect;
  label: string;
  value?: string;
  enabled: boolean;
  traits: string[];
  fg: number[] | null;
  bg: number[] | null;
  large: boolean;
  text: boolean;
  /** Where the app's source has it, such as `Row.swift:12`. */
  code?: string;
}
export interface Snapshot { screen: Size; elements: Element[]; omitted: number }

export function refs({ screen, elements }: Snapshot) {
  return {
    screen, elements: elements.map(({ role, frame, label, value, enabled, code }, index) =>
      ({ role, frame, label, value, enabled, code, ref: '@e' + (index + 1) })),
  };
}

function luminance(rgb: number[]) {
  const [r, g, b] = rgb.map(c => c / 255).map(c => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function audit({ screen, elements, omitted }: Snapshot, checkContrast: boolean) {
  const issues: object[] = [];
  let contrastChecked = 0;
  for (const element of elements) {
    const { label, role, frame, enabled, text, fg, bg, large } = element;
    const add = (check: string, title: string, why: string, fix: string, estimated = false) => {
      issues.push({
        id: String(issues.length + 1), check, title, why, fix, estimated,
        severity: check === 'label' ? 'error' : 'warning', elements: [{ label, role, frame }],
      });
    };
    const interactive = !['Heading', 'Image', 'StaticText', 'ProgressIndicator'].includes(role);
    if (interactive && !label) add('label', 'Missing label',
      'The control has no readable name.', 'Provide a short label describing its action.');
    if (!enabled) continue;
    if (interactive && Math.min(frame.width, frame.height) < 44) add('target', 'Small touch target',
      'The visible control is smaller than 44 points on one axis.', 'Check that the full hit area reaches 44 × 44 points.', true);
    if (!checkContrast || !text || !fg || !bg) continue;
    contrastChecked++;
    const a = luminance(fg), b = luminance(bg);
    const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    if (ratio < (large ? 3 : 4.5)) add('contrast', 'Low text contrast',
      'The estimated contrast is ' + ratio.toFixed(2) + ' to 1.', 'Choose more distinct text and background colors.', true);
  }
  return {
    screen, issues, elementsChecked: elements.length, contrastChecked,
    notes: [
      'Checks visible browser elements. Custom drawing and native accessibility behavior require a separate test.',
      ...(checkContrast ? ['Contrast estimates use text on solid backgrounds only.'] : []),
      ...(omitted ? [String(omitted) + ' more elements were omitted.'] : []),
    ],
  };
}

export function describe(snapshot: Snapshot, name: string, args: Record<string, unknown>) {
  const { screen, omitted } = snapshot;
  const elements = args.interactive_only ? snapshot.elements.filter(el =>
    !['Heading', 'StaticText', 'ProgressIndicator', 'Image'].includes(el.role)) : snapshot.elements;
  if (args.refs === true) {
    const all = refs(snapshot);
    return { ...all, elements: all.elements.filter((_el, index) => elements.includes(snapshot.elements[index])) };
  }
  if (args.reading_order === true) {
    return {
      screen, reader: 'Browser', omitted,
      stops: elements.map(({ label, value, role, traits, frame, code }) => ({
        announcement: [label, value, role].filter(Boolean).join(', '), label, value, traits, heading: role === 'Heading', frame, code,
        activation_point: { x: frame.x + frame.width / 2, y: frame.y + frame.height / 2 },
      })),
    };
  }
  const children = elements.map(({ role, frame, label, value, enabled, traits, code }) =>
    ({ role, frame, label, value, enabled, traits, code, children: [] }));
  return {
    screen, omitted,
    root: { role: 'Application', label: name, frame: { x: 0, y: 0, ...screen }, enabled: true, traits: [], children },
  };
}

export async function inspect(device: PreviewDevice, tool: string, args: Record<string, unknown>) {
  const { screen, display } = device;
  if (!screen) throw new Error('Launch an app before inspecting it.');
  const reply = await screen.request(display.size, { action: 'elements' });
  const snapshot = JSON.parse(await reply.text()) as Snapshot;
  if (screen !== device.screen || display.orientation !== device.display.orientation) throw new Error('The screen changed. Try again.');
  device.snapshot = snapshot;
  if (tool === 'accessibility_audit') return JSON.stringify(audit(snapshot, args.contrast === true));
  if (tool === 'assert_ui') {
    const key = String(args.predicate ?? 'visible');
    const matches = snapshot.elements.filter(node => (['label', 'role', 'value'] as const).every(field =>
      args[field] === undefined || String(args[field]).toLowerCase() === node[field]?.toLowerCase()));
    if (args.identifier !== undefined) throw new Error('Use a visible label or role.');
    const pass = ['absent', 'hidden'].includes(key) ? !matches.length && !snapshot.omitted
      : matches.some(node => key === 'visible' || key === 'exists' || (key === 'enabled' && node.enabled)
        || (key === 'disabled' && !node.enabled) || node.traits.includes(key));
    if (!pass) throw new Error('No match for that condition on the visible display.');
    return 'Verified on the app display.';
  }
  return JSON.stringify(describe(snapshot, source.name, args));
}

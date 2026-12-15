export const elementActions = [
  { value: 'assert_ui', label: 'Check State' },
  { value: 'scroll', label: 'Scroll to Element' },
  { value: 'drag', label: 'Drag and Drop' },
  { value: 'set_slider', label: 'Set Slider' },
] as const;

export const elementConditions = ['visible', 'hidden', 'exists', 'absent', 'enabled', 'disabled', 'selected', 'focused', 'checked', 'unchecked'];
export const scrollDirections = ['down', 'up', 'left', 'right'];

interface ElementForm {
  action: string;
  target: string;
  role: string;
  other: string;
  condition: string;
  direction: string;
  percent: number;
}

function selector(text: string, role = '') {
  const name = text.trim();
  if (!name || name === '#') return null;
  const identity = name.startsWith('#') ? { identifier: name.slice(1) } : { label: name };
  return role.trim() ? { ...identity, role: role.trim() } : identity;
}

/** Send structured selectors to preserve literal labels and require an exact match. */
export function elementArguments(form: ElementForm): Record<string, unknown> | null {
  const target = selector(form.target, form.role);
  if (!target) return null;
  const other = selector(form.other);
  switch (form.action) {
    case 'assert_ui':
      return { ...target, predicate: form.condition };
    case 'scroll':
      if (form.other.trim() && !other) return null;
      return { until: target, direction: form.direction, ...(other && { inside: other }) };
    case 'drag':
      return other && { from: target, to: other };
    case 'set_slider':
      return { ...target, value: form.percent };
    default: return null;
  }
}

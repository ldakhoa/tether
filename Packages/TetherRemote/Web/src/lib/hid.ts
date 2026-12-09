// Keys as the device understands them: `KeyboardEvent.code` (the physical key, whatever the
// layout) to its usage on the USB HID Keyboard/Keypad page (0x07), with the values the USB HID
// Usage Tables specification assigns. The device applies its own keyboard layout, as it does
// for a hardware keyboard.

const USAGES = new Map<string, number>([
  ['Enter', 0x28], ['Escape', 0x29], ['Backspace', 0x2A], ['Tab', 0x2B], ['Space', 0x2C],
  ['Minus', 0x2D], ['Equal', 0x2E], ['BracketLeft', 0x2F], ['BracketRight', 0x30],
  ['Backslash', 0x31], ['Semicolon', 0x33], ['Quote', 0x34], ['Backquote', 0x35],
  ['Comma', 0x36], ['Period', 0x37], ['Slash', 0x38], ['CapsLock', 0x39],
  ['PrintScreen', 0x46], ['ScrollLock', 0x47], ['Pause', 0x48], ['Insert', 0x49],
  ['Home', 0x4A], ['PageUp', 0x4B], ['Delete', 0x4C], ['End', 0x4D], ['PageDown', 0x4E],
  ['ArrowRight', 0x4F], ['ArrowLeft', 0x50], ['ArrowDown', 0x51], ['ArrowUp', 0x52],
  ['NumLock', 0x53], ['NumpadDivide', 0x54], ['NumpadMultiply', 0x55],
  ['NumpadSubtract', 0x56], ['NumpadAdd', 0x57], ['NumpadEnter', 0x58],
  ['NumpadDecimal', 0x63], ['IntlBackslash', 0x64], ['ContextMenu', 0x65],
  ['NumpadEqual', 0x67], ['NumpadComma', 0x85], ['IntlRo', 0x87], ['KanaMode', 0x88],
  ['IntlYen', 0x89], ['Convert', 0x8A], ['NonConvert', 0x8B], ['Lang1', 0x90], ['Lang2', 0x91],
  ['ControlLeft', 0xE0], ['ShiftLeft', 0xE1], ['AltLeft', 0xE2], ['MetaLeft', 0xE3],
  ['ControlRight', 0xE4], ['ShiftRight', 0xE5], ['AltRight', 0xE6], ['MetaRight', 0xE7],
]);

// Letters A–Z are 0x04–0x1D.
for (let index = 0; index < 26; index += 1) {
  USAGES.set(`Key${String.fromCharCode(65 + index)}`, 0x04 + index);
}
// Digits 1–9 then 0 are 0x1E–0x27.
for (let digit = 1; digit <= 9; digit += 1) USAGES.set(`Digit${digit}`, 0x1D + digit);
USAGES.set('Digit0', 0x27);
// Keypad 1–9 then 0 are 0x59–0x62.
for (let digit = 1; digit <= 9; digit += 1) USAGES.set(`Numpad${digit}`, 0x58 + digit);
USAGES.set('Numpad0', 0x62);
// F1–F12 are 0x3A–0x45; F13–F24 are 0x68–0x73.
for (let key = 1; key <= 12; key += 1) USAGES.set(`F${key}`, 0x39 + key);
for (let key = 13; key <= 24; key += 1) USAGES.set(`F${key}`, 0x5B + key);

/** The HID usage of a `KeyboardEvent.code`, or undefined for keys the table lacks. */
export function usageForCode(code: string): number | undefined {
  return USAGES.get(code);
}

/** True for Shift, Control, Option and Command themselves (0xE0–0xE7). */
export function isModifierUsage(usage: number): boolean {
  return usage >= 0xE0 && usage <= 0xE7;
}

export interface ModifierEventLike {
  shiftKey?: boolean;
  ctrlKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
}

/** The protocol's modifier bits: 1 Shift, 2 Control, 4 Option, 8 Command. */
export function modifierBits(event: ModifierEventLike): number {
  return (event.shiftKey ? 1 : 0) | (event.ctrlKey ? 2 : 0) | (event.altKey ? 4 : 0)
    | (event.metaKey ? 8 : 0);
}

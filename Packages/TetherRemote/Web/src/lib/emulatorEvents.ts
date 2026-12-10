// What the Calls and Messages card sends for an incoming call or text message on an Android
// emulator, checked against what the tools take, kept apart from the component so the page
// tests can check it.

/** The longest message, in UTF-16 code units, which is how a text message counts characters. */
export const MAX_MESSAGE_LENGTH = 500;

type Checked<T> = { args: T } | { error: string };

function checkedNumber(typed: string): Checked<{ number: string }> {
  const number = typed.trim();
  return /^\+?[0-9]{1,15}$/.test(number)
    ? { args: { number } }
    : { error: 'Enter a number of up to 15 digits, with an optional + first.' };
}

/** The arguments of `incoming_call`, or the reason they cannot be sent. */
export function callArgs(action: 'ring' | 'end', typed: string): Checked<{ action: 'ring' | 'end'; number: string }> {
  const number = checkedNumber(typed);
  return 'error' in number ? number : { args: { action, ...number.args } };
}

/** The arguments of `incoming_sms`, or the reason they cannot be sent. */
export function messageArgs(typed: string, message: string): Checked<{ number: string; text: string }> {
  const number = checkedNumber(typed);
  if ('error' in number) return number;
  const text = message.replace(/\r\n?/g, '\n');
  if (text === '') return { error: 'Enter a message.' };
  if (text.length > MAX_MESSAGE_LENGTH) return { error: `A message holds up to ${MAX_MESSAGE_LENGTH} characters.` };
  // Control characters other than a newline.
  if (/[^\P{Cc}\n]/u.test(text)) return { error: 'Remove tabs and other control characters from the message.' };
  return { args: { ...number.args, text } };
}

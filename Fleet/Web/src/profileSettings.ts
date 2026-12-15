export type ProfileChange = { action: 'profile'; name: string } | { action: 'leave' }
  | { action: 'password'; current: string; password: string } | { action: 'sign_out_others'; current: string };

export interface ProfileSettings {
  id: string;
  name: string;
  email: string;
  role: string;
  joined: string;
  otherSessions: number;
  save: (change: ProfileChange) => Promise<string>;
}

export function displayNameError(raw: string) {
  const name = raw.trim();
  return !name || Array.from(name).length > 60 || /\p{Cc}/u.test(name) ? 'Use a name of 1 to 60 characters without control characters.' : '';
}

export function passwordError(password: string, confirm: string) {
  if (Array.from(password).length < 8) return 'Use at least 8 characters.';
  if (new TextEncoder().encode(password).length > 1024) return 'Use at most 1,024 UTF-8 bytes.';
  return password === confirm ? '' : 'The new passwords don’t match.';
}

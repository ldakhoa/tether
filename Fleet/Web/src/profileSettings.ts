export type ProfileChange = { action: 'profile'; name: string } | { action: 'leave' }
  | { action: 'picture'; file: File | null }
  | { action: 'change_email'; current: string; email: string } | { action: 'cancel_email_change' }
  | { action: 'approve_email_change' | 'refuse_email_change'; id: string }
  | { action: 'password'; current: string; password: string } | { action: 'sign_out_others'; current: string };

export interface ProfileSettings {
  id: string;
  name: string;
  email: string;
  role: string;
  joined: string;
  otherSessions: number;
  picture?: string | null;
  pendingAddress?: { email: string; confirm: 'email' | 'administrator'; expires: number };
  proxyLinked?: boolean;
  company?: {
    links: { issuer: string; subject: string; linked: number; confirmed: boolean }[];
    proxySession: boolean;
    change: (action: 'link' | 'unlink', password: string) => Promise<void>;
  } | null;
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

export function picturePath(value?: string | null) {
  return value && /^\/api\/v1\/people\/[a-zA-Z0-9_-]+\/picture\/[a-zA-Z0-9_-]+$/.test(value) ? value : null;
}

export function pictureError(file: Pick<File, 'size' | 'type'>) {
  if (!file.size || file.size > 2 * 1024 * 1024 || !['image/png', 'image/jpeg'].includes(file.type)) {
    return 'Choose a PNG or JPEG up to 2 MiB.';
  }
  return '';
}

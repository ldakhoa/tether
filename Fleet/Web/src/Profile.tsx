import { MemberPicture } from './MemberPicture.tsx';
import { CompanyAccount } from './SignInLinks.tsx';
import { KeyRound, LogOut, Monitor, Moon, Sun } from 'lucide-react';
import { useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { createPortal } from 'react-dom';
import { setTheme, theme } from './theme.ts';
import { Badge } from './components/ui/badge.tsx';
import { useNoAnswerCleared } from './hubHooks.ts';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { displayNameError, passwordError, pictureError, type ProfileChange, type ProfileSettings } from './profileSettings.ts';

const themes = [
  ['system', 'System', Monitor],
  ['light', 'Light', Sun],
  ['dark', 'Dark', Moon],
] as const;

function ThemeSetting() {
  const current = useSyncExternalStore(theme.subscribe, theme.getSnapshot);
  const [temporary, setTemporary] = useState(false);
  return <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-border pt-4">
    <div>
      <div id="theme-label" className="font-medium">Theme</div>
      <div id="theme-note" className="detail" role="status">{temporary ? 'Storage unavailable. Applies to this page only.' : 'Applies to Fleet in this browser.'}</div>
    </div>
    <div role="radiogroup" aria-labelledby="theme-label" aria-describedby="theme-note" className="fleet-tabs max-sm:w-full">
      {themes.map(([value, label, Icon]) => <label key={value} className="cursor-pointer max-sm:flex-1">
        <input type="radio" className="peer sr-only" name="fleet-theme" value={value}
          checked={current === value} onChange={() => setTemporary(!setTheme(value))} />
        <span className="fleet-tab flex min-h-7 items-center justify-center gap-1.5 rounded-full border px-2.5 text-xs font-medium peer-focus-visible:ring-2 peer-focus-visible:ring-ring">
          <Icon size={14} aria-hidden />{label}
        </span>
      </label>)}
    </div>
  </div>;
}

type Editor = 'profile' | 'change_email' | 'password' | 'sign_out_others';

function ProfileForm({ settings, editor, saving, cancel, save, failure, clearFailure }: {
  settings: ProfileSettings; editor: Editor; saving: boolean; cancel: () => void; save: (change: ProfileChange) => void;
  failure: string; clearFailure: () => void;
}) {
  const [error, setError] = useState('');
  const title = editor === 'change_email' ? 'Request address change' : editor === 'profile' ? 'Save name' : editor === 'password' ? 'Change password' : 'Sign out other sessions';
  return <form aria-label={title} method="post" className="border-t border-border pt-3"
    onInput={() => { setError(''); clearFailure(); }} onKeyDown={event => {
      if (event.key === 'Escape' && !event.nativeEvent.isComposing && !saving) cancel();
    }} onSubmit={event => {
      event.preventDefault();
      if (saving) return;
      const form = event.currentTarget;
      const fields = new FormData(form);
      const value = (key: string) => String(fields.get(key) ?? '');
      if (editor === 'profile') {
        const name = value('name').trim();
        const invalid = displayNameError(name);
        if (invalid) { setError(invalid); form.querySelector('input')?.focus(); return; }
        if (name === settings.name) { cancel(); return; }
        save({ action: editor, name });
      } else {
        const current = value('current');
        if (editor === 'change_email') {
          save({ action: editor, current, email: value('email').trim() });
          return;
        }
        if (editor === 'sign_out_others') { save({ action: editor, current }); return; }
        const password = value('password');
        const confirm = value('confirm');
        const invalid = passwordError(password, confirm);
        if (invalid) {
          setError(invalid);
          form.querySelector<HTMLInputElement>(passwordError(password, password) ? '[name=password]' : '[name=confirm]')?.focus();
          return;
        }
        save({ action: editor, current, password });
      }
    }}>
    {editor === 'profile' ? <label>Display name
      <Input autoFocus required name="name" autoComplete="nickname" defaultValue={settings.name} disabled={saving} />
    </label> : <>
      <input type="text" hidden readOnly autoComplete="username" value={settings.email} />
      {editor === 'change_email' && <label>New email address
        <Input name="email" type="email" autoComplete="email" maxLength={254} required disabled={saving} />
      </label>}
      <label>Current password
        <Input autoFocus required name="current" type="password" autoComplete="current-password" disabled={saving} />
      </label>
      {editor === 'password' && <>
        <label>New password
          <Input required name="password" type="password" autoComplete="new-password" disabled={saving} />
          <span className="detail">Use at least 8 characters.</span>
        </label>
        <label>Confirm new password
          <Input required name="confirm" type="password" autoComplete="new-password" disabled={saving} />
        </label>
      </>}
      <p className="detail">{editor === 'change_email'
        ? 'Keep using your current address until the new one is confirmed by email or by another administrator. This replaces any earlier request.'
        : editor === 'password' ? 'Other sessions, administrator tokens and any pending email change will end. You stay signed in here. Your other tokens keep working: check them under Tokens afterwards.'
        : 'Other browser sessions will end. You stay signed in here and your tokens keep working.'}</p>
    </>}
    {(error || failure) && <p className="text-xs text-error" role="alert">{error || failure}</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="outline" disabled={saving} onClick={cancel}>Cancel</Button>
      <Button type="submit" disabled={saving}>{saving ? 'Saving…' : title}</Button>
    </div>
  </form>;
}

export function Profile({ settings }: { settings: ProfileSettings }) {
  const file = useRef<HTMLInputElement>(null);
  const [editor, setEditor] = useState<Editor | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  useNoAnswerCleared(error, setError);
  const trigger = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    if (!editor && !saving && trigger.current) {
      trigger.current.focus();
      trigger.current = null;
    }
  }, [editor, saving]);
  const container = document.getElementById('profile-controls');
  if (!container) return null;
  function close() {
    setEditor(null);
    setError('');
  }
  async function save(change: ProfileChange) {
    if (saving) return;
    setSaving(true);
    setNotice('');
    setError('');
    try {
      setNotice(await settings.save(change));
      close();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : 'Could not update your profile.');
    } finally { setSaving(false); }
  }
  function edit(kind: Editor, label: string) {
    return <Button size="sm" variant="outline" disabled={saving || !!editor} aria-expanded={editor === kind} onClick={event => {
      trigger.current = event.currentTarget;
      setEditor(kind);
      setNotice('');
      setError('');
    }}>{label}</Button>;
  }
  function form(kind: Editor) {
    return editor === kind && <ProfileForm settings={settings} editor={kind} saving={saving} cancel={close} save={save}
      failure={error} clearFailure={() => setError('')} />;
  }
  const { name, email, role, joined, otherSessions } = settings;
  return createPortal(<>
    <section aria-labelledby="profile-heading">
      <h2 id="profile-heading">Profile</h2>
      <div className="mt-4 flex flex-wrap items-center gap-3">
        <MemberPicture name={name} picture={settings.picture} large />
        <div className="min-w-0 flex-1 basis-40 wrap-anywhere">
          <div className="flex flex-wrap items-center gap-2"><strong className="font-medium">{name}</strong><Badge>{role}</Badge></div>
          <div className="detail">{email} · Joined {joined}</div>
        </div>
        {edit('profile', 'Edit name')}
      </div>
      {form('profile')}
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <input ref={file} type="file" hidden accept="image/png,image/jpeg" aria-label="Profile picture"
          onChange={event => {
            const selected = event.currentTarget.files?.[0];
            event.currentTarget.value = '';
            if (!selected || saving || editor) return;
            setNotice('');
            const failure = pictureError(selected);
            if (failure) { setError(failure); return; }
            void save({ action: 'picture', file: selected });
          }} />
        <Button variant="outline" size="sm" disabled={saving || !!editor} onClick={() => file.current?.click()}>
          {settings.picture ? 'Replace picture…' : 'Add picture…'}
        </Button>
        {settings.picture && <Button variant="outline" size="sm" disabled={saving || !!editor}
          onClick={() => save({ action: 'picture', file: null })}>Remove picture</Button>}
        <span className="detail">Visible to your team · PNG or JPEG · Up to 2 MiB and 4096 px per side</span>
      </div>
      <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-border pt-4">
        <div className="min-w-0 flex-1 basis-40 wrap-anywhere">
          <p>Email address</p>
          {settings.proxyLinked ? <p className="detail">Managed by your sign-in provider.</p>
            : settings.pendingAddress ? <p className="detail">{settings.pendingAddress.email} · {settings.pendingAddress.confirm === 'email'
              ? 'Check this mailbox' : 'Waiting for another administrator'} · Expires {new Date(settings.pendingAddress.expires * 1000).toLocaleString()}</p>
            : <p className="detail">No change pending.</p>}
        </div>
        {settings.pendingAddress && <Button size="sm" variant="outline" disabled={saving || !!editor}
          onClick={() => save({ action: 'cancel_email_change' })}>Cancel request</Button>}
        {!settings.proxyLinked && edit('change_email', 'Change email…')}
      </div>
      {form('change_email')}
      <ThemeSetting />
      {settings.company && <CompanyAccount company={settings.company} />}
    </section>
    <section aria-labelledby="security-heading">
      <h2 id="security-heading">Security</h2>
      <div className="flex flex-wrap items-center gap-3 border-b border-border py-4">
        <KeyRound size={16} aria-hidden />
        <div className="flex-1 basis-40">Password</div>
        {edit('password', 'Change password…')}
      </div>
      {form('password')}
      <div className="flex flex-wrap items-center gap-3 pt-4">
        <Monitor size={16} aria-hidden />
        <div className="flex-1 basis-40">Browser sessions
          <div className="detail">This browser{otherSessions ? ` and ${otherSessions} other ${otherSessions === 1 ? 'session' : 'sessions'}` : ' only'}</div>
        </div>
        {edit('sign_out_others', 'Sign out others…')}
      </div>
      {form('sign_out_others')}
      <div className="mt-4 flex justify-end border-t border-border pt-4">
        <Button variant="outline" disabled={saving || !!editor} onClick={() => save({ action: 'leave' })}>
          <LogOut size={14} aria-hidden />Sign out of this browser
        </Button>
      </div>
    </section>
    {!editor && error && <p className="my-3 text-sm text-error" role="alert">{error}</p>}
    <p className="detail" role="status">{notice}</p>
  </>, container);
}

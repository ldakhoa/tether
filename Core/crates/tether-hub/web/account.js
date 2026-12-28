'use strict';

const byId = id => document.getElementById(id);
const roles = { admin: 'Admin', developer: 'Developer', qa: 'QA', viewer: 'Viewer' };
const route = location.pathname;
const terminalPage = route === '/cli-login';
const linkAction = route === '/accept' || route === '/reset';
const confirmAddress = route === '/confirm-email';
const secret = linkAction || confirmAddress ? location.hash.slice(1) : '';
if (linkAction || confirmAddress) history.replaceState(null, '', route);
let profile;
let pendingAddress;
let addressRequests = [];
let proxyLinked = false;
let company;
let signOutUrl;
let workspaceName;
let workspaceLogo = null;
let otherSessions = 0;
let enhancedProfile = false;
let busy = false;
let dashboard = null;
let invitations = [];
let teamMembers = [];
let enhancedMembers = false;
let emailDelivery = false;
let tokenSettings = null;
let enhancedTokens = false;
let enhancedHooks = false;
let enhancedInvitations = false;
let enhancedGrace = false;
let enhancedHub = false;
let gracePolicy = null;

function connectSettingsDashboard(draw, features) {
  dashboard = draw;
  enhancedProfile = Boolean(features?.profile && byId('profile-controls'));
  if (enhancedProfile) {
    byId('profile-form').closest('section').hidden = true;
    byId('password-form').reset();
    byId('password-form').closest('section').hidden = true;
    byId('sign-out').hidden = true;
  }
  enhancedHooks = Boolean(features?.hooks && byId('hook-controls'));
  if (enhancedHooks) {
    hookGeneration++;
    editHook(null);
    byId('hook-list').replaceChildren();
    byId('hook-list').closest('section').hidden = true;
    hookForm.closest('section').hidden = true;
  }
  enhancedInvitations = Boolean(features?.invitations);
  enhancedMembers = Boolean(features?.members && byId('member-filter'));
  if (enhancedMembers) byId('members').replaceChildren();
  enhancedTokens = Boolean(features?.tokens && byId('token-controls'));
  if (enhancedTokens) {
    byId('token-form').closest('section').hidden = true;
    byId('token-list').closest('section').hidden = true;
    byId('token-list').replaceChildren();
  }
  enhancedHub = Boolean(features?.hub && byId('hub'));
  enhancedGrace = Boolean(features?.disconnectGrace);
  if (enhancedGrace) byId('disconnect-controls').replaceChildren();
  if (enhancedInvitations) byId('invitations').replaceChildren();
  if (enhancedHub && profile?.role === 'admin' && !linkAction) {
    byId('tabs').querySelector('[href="#hub"]').hidden = false;
    if (location.hash === '#hub') { showTab(); return; }
  }
  publishSettings();
}

function publishSettings() {
  if (!dashboard) return;
  const title = byId('title').textContent;
  if (!profile || linkAction || confirmAddress || terminalPage || byId('tabs').hidden) {
    dashboard({ view: 'access', title });
    return;
  }
  const tabs = Array.from(byId('tabs').querySelectorAll('a')).filter(tab => !tab.hidden);
  dashboard({ view: 'settings', title, workspace: workspaceName, logo: workspaceLogo, member: profile.name, picture: profile.picture, role: roles[profile.role],
    leave: () => byId('sign-out').click(),
    profile: enhancedProfile && !byId('profile').hidden ? { id: profile.id, name: profile.name, email: profile.email,
      role: roles[profile.role], joined: date(profile.joined), otherSessions, save: saveProfile,
      pendingAddress, proxyLinked, company, picture: profile.picture } : null,
    hubEmail: profile.email,
    hub: enhancedHub && location.hash === '#hub' && profile.role === 'admin' ? profile.id : null,
    grace: location.hash === '#defaults' && profile.role === 'admin' ? gracePolicy : null,
    invitations: location.hash === '#team' && profile.role === 'admin' ? invitations : [],
    addressReview: enhancedMembers && location.hash === '#team' && profile.role === 'admin'
      ? { owner: profile.id, items: addressRequests, save: saveProfile } : null,
    members: enhancedMembers && location.hash === '#team' && profile.role === 'admin' ? teamMembers : [],
    tokens: enhancedTokens && location.hash === '#tokens' ? tokenSettings : null,
    hooks: enhancedHooks && location.hash === '#hooks' && profile.role !== 'viewer' ? { owner: profile.id, request: requestHooks } : null,
    tabs: tabs.map(tab => ({ label: tab.textContent, href: tab.hash, active: tab.hasAttribute('aria-current') })) });
}

function announce(text, failed = false) {
  byId('message').textContent = text;
  byId('message').classList.toggle('failure', failed);
}

function accountFetch(url, options = {}) {
  // WebKit sends Origin: null on same-origin writes under the page's no-referrer
  // policy. Send only the origin for writes, never the account path or query.
  return fetch(url, {
    ...options, mode: 'same-origin', cache: 'no-store', redirect: 'error',
    referrerPolicy: options.method && options.method !== 'GET' ? 'strict-origin' : 'no-referrer',
  });
}

async function request(action, fields = {}) {
  const upload = action === 'upload_logo';
  const administrator = action === 'administrator_token';
  const from = !action && !linkAction && !confirmAddress && (terminalPage || location.search)
    ? '?path=' + encodeURIComponent(terminalPage ? '/cli-login' : returnPath()) : '';
  const url = administrator ? '/api/v1/admin/tokens' : upload ? '/api/account/logo' : action === 'leave' ? '/api/leave' : '/api/account' + from;
  const response = await accountFetch(url, {
    ...(action ? { method: 'POST', headers: { 'Content-Type': upload ? fields.file.type : 'application/json' },
      body: upload ? fields.file : JSON.stringify(administrator ? { name: fields.name, days: fields.days } : { action, ...fields }) } : {}),
  });
  if (!response.ok) {
    const problem = await response.json().catch(() => null);
    const message = typeof problem?.error === 'string' ? problem.error.trim() : '';
    throw new Error(message || `Account request failed (HTTP ${response.status}).`);
  }
  return response.json();
}

function date(seconds) {
  return new Date(seconds * 1000).toLocaleDateString(undefined, { dateStyle: 'medium' });
}

function showSecret(result, action) {
  const token = Boolean(result.token);
  byId('secret-title').textContent = token ? 'Your new token' : action === 'reset' ? 'Password reset link' : 'Invitation link';
  byId('secret-hint').textContent = token ? 'Save this token somewhere private. You won’t see it again.'
    : `Share this link only with the intended recipient. It expires ${action === 'reset' ? 'in two hours' : 'in seven days'}.`;
  if (result.delivery === 'unconfirmed') {
    byId('secret-hint').textContent = 'Delivery is unconfirmed. The email may already have arrived. '
      + byId('secret-hint').textContent;
  }
  byId('secret-value').value = token ? result.token : new URL(result.link, location.origin).href;
  byId('copy').textContent = 'Copy';
  uncover(false);
  byId('secret').showModal();
  byId('copy').focus();
}

// The value stays covered until someone asks to see it. Copy works without showing it.
function uncover(shown) {
  const label = shown ? 'Hide' : 'Show';
  byId('secret-value').type = shown ? 'text' : 'password';
  byId('secret-show').title = label;
  byId('secret-show').setAttribute('aria-label', label);
  byId('secret-show').setAttribute('aria-pressed', String(shown));
}
byId('secret-show').addEventListener('click', () => uncover(byId('secret-value').type === 'password'));

// The close event arrives on a later task. Clear the link immediately on
// Done or Escape and leave any newly opened dialog alone.
function clearSecret() {
  byId('secret-value').value = '';
}
byId('secret').addEventListener('cancel', clearSecret);
byId('secret').addEventListener('close', () => {
  if (byId('secret').open) return;
  clearSecret();
  if (enhancedTokens && location.hash === '#tokens') byId('new-token')?.focus();
});
byId('done').addEventListener('click', () => {
  clearSecret();
  byId('secret').close();
});
byId('copy').addEventListener('click', async () => {
  const value = byId('secret-value');
  try {
    await navigator.clipboard.writeText(value.value);
    byId('copy').textContent = 'Copied';
  } catch {
    uncover(true);
    value.select();
    byId('copy').textContent = 'Use Copy in the Edit menu';
  }
});

async function savePicture(file) {
  const response = await accountFetch('/api/v1/profile/picture', {
    ...(file ? { method: 'PUT', headers: { 'Content-Type': file.type }, body: file } : { method: 'DELETE' }),
  });
  const result = await response.json().catch(() => null);
  if (!response.ok || !result) throw Error(result?.error || 'Could not update your picture. Check your profile before trying again.');
  return result;
}

async function saveProfile(fields) {
  if (busy) throw new Error('Wait for the previous change to finish.');
  busy = true;
  announce('');
  try {
    const { action, ...values } = fields;
    const result = action === 'picture' ? await savePicture(values.file) : await request(action, values);
    if (action === 'leave') {
      location.replace(signOutUrl || '/');
      return '';
    }
    try { await load(); }
    catch { return 'Saved. Reload the page to see the latest account details.'; }
    if (action === 'picture') return values.file ? 'Picture saved.' : 'Picture removed.';
    if (action === 'sign_out_others') return result.ended === 1 ? 'Ended 1 other session.' : `Ended ${result.ended} other sessions.`;
    if (action === 'change_email') return result.confirm === 'email' ? 'Check the new mailbox for a confirmation link.' : 'Waiting for another administrator.';
    if (action === 'cancel_email_change') return 'Address request cancelled.';
    if (action === 'approve_email_change') return 'Address approved.';
    if (action === 'refuse_email_change') return 'Address request declined.';
    return action === 'password' ? passwordChanged(result) : 'Display name saved.';
  } finally { busy = false; }
}

/**
 * What to say after a password change. Administrator tokens end with the old password. The
 * member's other tokens keep working, so the count reminds them to look: whoever knew the old
 * password could have made one.
 */
function passwordChanged(result) {
  let text = 'Password changed.';
  const ended = result.admin_tokens_ended;
  if (ended) text += ended === 1 ? ' 1 administrator token ended.' : ` ${ended} administrator tokens ended.`;
  const kept = result.tokens_kept;
  if (kept === 1) text += ' 1 token of yours still works: revoke it under Tokens if you did not create it.';
  else if (kept > 1) text += ` ${kept} tokens of yours still work: under Tokens, revoke any you did not create.`;
  return text;
}

/** Where a person goes once they are signed in, when no page sent them here. */
const FIRST_PAGE = '/#builds';

/**
 * Where a person goes once they are signed in: the page they were sent from (`?next=`) when it is
 * a page of this hub, else Builds. Anything that leaves the hub is ignored: an address
 * with another host, a protocol-relative `//host` or `/\host` (which browsers read as one), or a
 * path that normalizes into one. The browser's own parser decides, not a pattern.
 */
function returnPath() {
  const wanted = new URLSearchParams(location.search).get('next');
  if (!wanted || !wanted.startsWith('/')) return FIRST_PAGE;
  let target;
  try { target = new URL(wanted, location.origin); } catch { return FIRST_PAGE; }
  if (target.origin !== location.origin) return FIRST_PAGE;
  if (['/account', '/accept', '/reset', '/setup', '/join'].includes(target.pathname)) return FIRST_PAGE;
  const path = target.pathname + target.search + target.hash;
  return path.startsWith('//') ? FIRST_PAGE : path;
}

async function submit(control, action, fields, redirect = false, onError = message => announce(message, true)) {
  if (busy) return false;
  busy = true;
  control.disabled = true;
  announce('');
  try {
    const memberChange = action === 'role' || action === 'remove';
    let result;
    try {
      result = await request(action, fields);
    } catch (error) {
      if (!memberChange) throw error;
      // Another admin may have changed the roster while confirmation was
      // open. Refresh once before restoring focus. Never repeat the POST.
      try { await load(); }
      catch { throw new Error(error.message + ' Reload the page to check the team.'); }
      throw error;
    }
    if (redirect) {
      if ((terminalPage || confirmAddress) && action === 'sign_in') {
        byId('entry').reset();
        await load();
        return true;
      }
      if (action === 'accept' && route === '/accept' && byId('choose-picture-after-join').checked === true) {
        location.replace('/account#profile');
        return true;
      }
      location.replace(action === 'leave' ? signOutUrl || '/' : returnPath());
      return true;
    }
    const accepted = result.delivery === 'accepted';
    if (accepted) announce(`Mail server accepted the email. The link expires ${expiry(result.expires)}.`);
    else if (result.token || result.link) showSecret(result, action);
    else if (action === 'password') announce(passwordChanged(result));
    else if (action === 'revoke') announce('Token revoked.');
    else if (action === 'revoke_reset') announce('Password reset link revoked.');
    else announce(action === 'revoke_invitation' ? 'Invitation revoked.' : 'Saved.');
    try { await load(); }
    catch (error) {
      if (result.token) {
        onError('Token created. Reload the page to see it in your list.');
        return true;
      }
      if (!memberChange && !result.delivery) throw error;
      const saved = accepted ? 'Mail server accepted the email.' : 'Saved.';
      onError(`${saved} Reload the page to see the latest team.`);
    }
    return true;
  } catch (error) {
    onError(fields.email_link ? `${error.message} Check pending links before creating another link.` : error.message);
    return false;
  } finally {
    busy = false;
    control.disabled = false;
  }
}

function bind(form, action, fields = values => values, redirect = false) {
  form.onsubmit = async event => {
    event.preventDefault();
    const values = Object.fromEntries(new FormData(form));
    if (await submit(form.querySelector('button'), action, fields(values), redirect) && action === 'password') form.reset();
  };
}

function drawLogo(path) {
  workspaceLogo = path || null;
  byId('logo-preview').src = workspaceLogo || '/fleet-icon.png';
  byId('choose-logo').textContent = workspaceLogo ? 'Replace Logo…' : 'Upload Logo…';
  byId('remove-logo').hidden = !workspaceLogo;
}

const logoFile = byId('logo-file');
byId('choose-logo').onclick = () => { if (!busy) logoFile.click(); };
logoFile.onchange = async () => {
  const file = logoFile.files[0];
  logoFile.value = '';
  if (!file || busy) return;
  if (!['image/png', 'image/jpeg'].includes(file.type) || !file.size || file.size > 2 * 1024 * 1024) {
    announce('Choose a PNG or JPEG logo up to 2 MB.', true);
    return;
  }
  await submit(byId('choose-logo'), 'upload_logo', { file });
};
byId('remove-logo').onclick = () => submit(byId('remove-logo'), 'remove_logo', {});

// Only the configured proxy may send the browser outside the hub.
function companyUrl(value) {
  if (typeof value !== 'string') return null;
  try {
    const url = new URL(value);
    const local = url.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
    return !url.username && !url.password && (url.protocol === 'https:' || local) ? url.href : null;
  } catch { return null; }
}

async function proxyRequest(fields) {
  const response = await accountFetch('/api/account/sign-in-proxy', {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(fields),
  });
  const data = await response.json().catch(() => null);
  if (!response.ok || !data) throw Error(data?.error || 'Company sign-in is unavailable on this hub.');
  return data;
}

function companyEntry(data) {
  const details = byId('company');
  const button = byId('company-sign-in');
  const notice = byId('company-note');
  const signIn = companyUrl(data.signInUrl);
  const reason = value => ({
    needs_link: 'Sign in with your password and link your company account under Profile.',
    email_not_verified: 'Your company has not verified your email address.',
    removed: 'This account has been removed. Contact your administrator.',
    not_invited: 'Your account needs an invitation.',
  })[value];
  details.hidden = false;
  details.open = !!signIn || !!data.reason;
  notice.textContent = reason(data.reason) || 'Use this if your team has a sign-in proxy.';
  button.onclick = async () => {
    if (busy) return;
    busy = button.disabled = true;
    try {
      const result = await proxyRequest({ action: 'sign_in' });
      if (result.signedIn) {
        if (terminalPage) await load();
        else location.replace(returnPath());
      } else if (reason(result.reason)) announce(reason(result.reason), true);
      else if (signIn) location.replace(signIn);
      else announce('Open the hub through your company’s sign-in page, or sign in with your password.', true);
    } catch (error) { announce(error.message, true); }
    finally { busy = button.disabled = false; }
  };
}

function entry(data) {
  drawLogo(null);
  const reset = route === '/reset';
  const setup = !linkAction && data.setup;
  const signIn = !linkAction && data.initialized;
  const available = linkAction ? Boolean(secret) : setup || signIn;
  const form = byId('entry');
  byId('picture-after-join').hidden = route !== '/accept';
  byId('access').hidden = false;
  byId('tabs').hidden = true;
  for (const id of ['profile', 'tokens', 'team', 'hooks', 'defaults', 'hub']) byId(id).hidden = true;
  form.hidden = !available;
  byId('title').textContent = reset ? 'Reset password' : linkAction ? 'Join the fleet' : setup ? 'Set up accounts' : 'Sign in';
  byId('explanation').textContent = !available ? (linkAction ? 'Open the complete link your administrator sent you.' : 'Ask the person running this hub to set up accounts on the hub machine.')
    : setup ? 'Create the first administrator. This disables existing join links and signs out everyone using them.'
      : signIn ? 'Use your fleet email and password. If you started the hub with tether lend, set a password on that computer with tether hub admin init.' : 'Choose a password with at least 8 characters.';
  for (const [id, hidden] of [['display-name', signIn || reset], ['email', linkAction]]) {
    byId(id).hidden = hidden;
    byId(id).querySelector('input').disabled = hidden;
  }
  form.elements.password.autocomplete = signIn ? 'current-password' : 'new-password';
  form.querySelector('button').textContent = setup ? 'Create Administrator' : signIn ? 'Sign In' : reset ? 'Reset Password' : 'Join Fleet';
  bind(form, linkAction ? 'accept' : setup ? 'setup' : 'sign_in', values => linkAction ? { ...values, name: values.name || '', secret } : values, true);
  publishSettings();
  if (signIn && !confirmAddress) companyEntry(data);
  if (terminalPage && signIn) {
    byId('terminal').hidden = false;
    byId('terminal-owner').textContent = 'Sign in above to check your code.';
    byId('terminal-code').onsubmit = event => event.preventDefault();
  }
  if (linkAction && available) void checkLink(form);
}

// Send a personal link only in the same-origin request body. Checking it never signs anyone in.
async function checkLink(form, usual = byId('explanation').textContent) {
  const hint = byId('explanation');
  const retry = byId('check-link-again');
  const reset = route === '/reset';
  retry.hidden = form.hidden = true;
  hint.textContent = 'Checking this link…';
  try {
    const response = await accountFetch('/api/account/check-link', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ secret, reset }),
    });
    const details = await response.json().catch(() => null);
    if (response.status === 403) {
      hint.textContent = typeof details?.error === 'string' && details.error.trim()
        ? details.error.trim() : 'This link is invalid or has expired. Ask your administrator for a new one.';
      return;
    }
    if (!response.ok || details?.valid !== true) throw Error();
    const workspace = details.workspace || 'this fleet';
    hint.textContent = reset ? usual : 'Join ' + workspace + ' as ' + roles[details.role] + '. ' + usual;
    form.hidden = false;
  } catch {
    hint.textContent = 'Could not check this link. ' + usual;
    retry.onclick = () => checkLink(form, usual);
    retry.hidden = false;
    // The form checks the link again when submitted.
    form.hidden = false;
  }
}

// The user code only comes from this input. A link must never supply a request to approve.
async function terminalSignIn() {
  const code = byId('terminal-input');
  const look = byId('terminal-look');
  const review = byId('terminal-review');
  const status = byId('terminal-status');
  const retry = byId('terminal-retry');
  const kind = byId('terminal-kind');
  const pool = byId('terminal-pool');
  const days = byId('terminal-days');
  const name = byId('terminal-name');
  const deny = byId('terminal-deny');
  const approve = byId('terminal-approve');
  const url = '/api/account/cli-logins';
  const kinds = new Map([['view', 'Read only'], ['build', 'Write builds and reviews'], ['device', 'Control devices']]);
  byId('tabs').hidden = byId('entry').hidden = byId('explanation').hidden = true;
  byId('access').hidden = byId('terminal').hidden = false;
  byId('title').textContent = 'Command-line sign-in';
  byId('terminal-heading').hidden = true;
  byId('terminal-owner').textContent = 'Signed in as ' + profile.email;
  publishSettings();
  let requestCode = '';
  let pending = false;
  const send = async fields => {
    const response = await accountFetch(url, {
      ...(fields ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(fields) } : {}) });
    const result = await response.json().catch(() => null);
    if (!response.ok || !result) {
      const seconds = response.status === 429 && Number(response.headers.get('retry-after'));
      const fallback = response.status === 404 && !fields ? 'This hub does not offer command-line sign-in.' : 'Could not check this request.';
      throw Error((result?.error || fallback) + (seconds > 0 ? ' Wait ' + seconds + ' seconds.' : ''));
    }
    return result;
  };
  function clear() {
    requestCode = '';
    review.hidden = true;
    for (const field of ['client', 'address', 'asked', 'expires']) byId('terminal-' + field).textContent = '';
    status.textContent = '';
  }
  function lock(value) {
    pending = value;
    code.disabled = look.disabled = deny.disabled = approve.disabled = value;
  }
  code.oninput = clear;
  review.onsubmit = event => event.preventDefault();
  look.disabled = retry.hidden = true;
  status.textContent = 'Checking sign-in options…';
  let options;
  try { options = await send(); }
  catch (error) {
    status.textContent = error.message;
    retry.hidden = false;
    retry.onclick = terminalSignIn;
    return;
  }
  const choices = options.kinds.filter(value => kinds.has(value));
  if (!options.enabled || !choices.length) {
    status.textContent = !options.enabled ? 'Command-line sign-in is off on this hub.' : 'Your role cannot approve a command line.';
    return;
  }
  const pools = profile.role === 'admin' ? options.pools ?? [] : [];
  status.textContent = '';
  look.disabled = false;
  kind.replaceChildren(...choices.map(value => new Option(kinds.get(value), value)));
  pool.replaceChildren(new Option('No preference', ''), ...pools.map(value => new Option(value, value)));
  kind.onchange = () => {
    pool.value = '';
    byId('terminal-pool-label').hidden = kind.value !== 'device' || !pools.length;
  };
  byId('terminal-code').onsubmit = async event => {
    event.preventDefault();
    if (pending) return;
    clear();
    const user_code = code.value.trim();
    if (!user_code) { code.focus(); return; }
    lock(true);
    status.textContent = 'Checking this code…';
    try {
      const row = await send({ action: 'look', user_code });
      requestCode = user_code;
      status.textContent = 'Check the code and address against your terminal before approving.';
      byId('terminal-client').textContent = row.client;
      byId('terminal-address').textContent = row.address || 'Unknown';
      byId('terminal-asked').textContent = new Date(row.asked * 1000).toLocaleString();
      byId('terminal-expires').textContent = new Date(row.expires * 1000).toLocaleString();
      name.value = row.client;
      kind.value = choices[0];
      kind.onchange();
      days.max = String(Math.min(365, options.max_days));
      days.value = String(Math.min(30, Number(days.max)));
      review.hidden = false;
      byId('terminal-prompt').focus();
    } catch (error) { status.textContent = error.message; }
    finally { lock(false); }
  };
  async function decide(action) {
    if (pending || !requestCode || requestCode !== code.value.trim()) return;
    const fields = { action, user_code: requestCode };
    if (action === 'approve') {
      if (!review.reportValidity() || !choices.includes(kind.value)) return;
      fields.kind = kind.value;
      fields.days = Number(days.value);
      fields.name = name.value.trim();
      if (fields.kind === 'device' && pools.includes(pool.value)) fields.pool = pool.value;
    }
    clear();
    lock(true);
    status.textContent = 'Sending your decision…';
    try {
      const result = await send(fields);
      status.textContent = action === 'deny' ? 'Request denied.' : 'Approved. Return to your terminal.'
        + (result.ungranted ? ' An administrator must add the token ID to a device pool before it can be used.' : '');
      code.value = '';
      byId('terminal-code').hidden = true;
      byId('terminal-finish').hidden = false;
      byId('terminal-finish').focus();
    } catch (error) {
      lock(false);
      status.textContent = error.message + ' Check your terminal before checking the code again.';
      code.focus();
    }
  }
  approve.onclick = () => decide('approve');
  deny.onclick = () => decide('deny');
  code.focus();
}

function showAddressConfirmation() {
  byId('tabs').hidden = byId('entry').hidden = byId('explanation').hidden = true;
  byId('access').hidden = byId('confirm-address').hidden = false;
  byId('title').textContent = 'Confirm your new email address';
  const apply = byId('address-apply');
  const detail = byId('address-impact');
  apply.hidden = !secret || pendingAddress?.confirm !== 'email';
  detail.textContent = apply.hidden
    ? 'Open the complete link in the new mailbox while signed in to the account that requested it.'
    : 'Change ' + profile.email + ' to ' + pendingAddress.email + '? Your other browsers will sign out and unused invitation and reset links will stop working.';
  apply.onclick = async () => {
    if (apply.hidden || apply.disabled) return;
    apply.disabled = true;
    try {
      const result = await request('confirm_email', { secret });
      detail.textContent = 'Your address is now ' + result.email + '.';
      apply.hidden = true;
      announce('Email address confirmed.');
    } catch (error) {
      announce(error.message + ' Check your profile before trying again.', true);
    }
  };
  publishSettings();
}

function roleOptions(select, role) {
  select.replaceChildren(...Object.entries(roles).map(([value, name]) => new Option(name, value, false, value === role)));
}

function row(list, name, detail) {
  const item = document.createElement('li');
  const description = document.createElement('div');
  const note = document.createElement('div');
  note.className = 'detail';
  note.textContent = detail;
  description.append(name, note);
  const actions = document.createElement('div');
  actions.className = 'actions';
  item.append(description, actions);
  list.append(item);
  return actions;
}

function button(actions, name, action, id, question) {
  const control = document.createElement('button');
  control.type = 'button';
  control.textContent = name;
  if (['remove', 'revoke', 'revoke_invitation', 'revoke_reset'].includes(action)) control.className = 'failure';
  control.onclick = () => {
    if (action === 'reset' && emailDelivery) {
      const dialog = byId('reset-link');
      const toggle = byId('reset-email-link');
      byId('reset-link-impact').textContent = question;
      toggle.checked = false;
      byId('cancel-reset').onclick = () => dialog.close();
      byId('confirm-reset').onclick = () => {
        dialog.close();
        submit(control, action, { id, ...emailChoice(toggle.checked) });
      };
      dialog.showModal();
    } else if (confirm(question)) submit(control, action, { id });
  };
  actions.append(control);
}

function emailChoice(checked) {
  return emailDelivery && checked === true ? { email_link: true } : {};
}

function expiry(seconds) {
  return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

function drawPendingLinks(links, resets, members) {
  const people = new Map(members.map(member => [member.id, member.name]));
  function entry(link, reset) {
    const issuer = link.issuer === profile.id ? 'you' : people.get(link.issuer);
    const expires = expiry(link.expires);
    const action = reset ? 'revoke_reset' : 'revoke_invitation';
    const issued = issuer ? `${reset ? 'Created' : 'Invited'} by ${issuer}` : 'Issuer unknown';
    const detail = `${reset ? 'Password reset' : 'Invitation'} · ${roles[link.role]} · ${issued} · Expires ${expires}`;
    return { id: link.id, email: link.email, reset, detail, revoke: control => submit(control, action, { id: link.id }) };
  }
  invitations = [...resets.map(link => entry(link, true)), ...links.map(link => entry(link, false))];
  byId('pending-invitations').hidden = !invitations.length;
  byId('pending-title').textContent = `${resets.length ? 'Pending links' : 'Pending invitations'} (${invitations.length})`;
  if (enhancedInvitations) return;
  const list = byId('invitations');
  list.replaceChildren();
  for (const link of invitations) {
    button(row(list, link.email, link.detail), 'Revoke…', link.reset ? 'revoke_reset' : 'revoke_invitation', link.id,
      `Revoke the ${link.reset ? 'password reset link' : 'invitation'} for ${link.email}? The link will stop working.`);
  }
}

function drawTeam(members) {
  teamMembers = members.map(member => ({
    id: member.id, name: member.name, picture: member.picture, email: member.email, role: member.role, joined: date(member.joined),
    emailDelivery,
    change: member.id === profile.id ? null : (control, action, role, emailLink, onError) =>
      submit(control, action, { id: member.id, ...(action === 'role' && { role }),
        ...(action === 'reset' && emailChoice(emailLink)) }, false, onError),
  }));
  if (enhancedMembers) return;
  const list = byId('members');
  list.replaceChildren();
  for (const member of members) {
    const actions = row(list, member.name, `${member.email} · Joined ${date(member.joined)}`);
    if (member.id === profile.id) {
      actions.textContent = 'Admin · You';
      continue;
    }
    const select = document.createElement('select');
    select.setAttribute('aria-label', `Role for ${member.name}`);
    roleOptions(select, member.role);
    select.onchange = async () => {
      const warning = member.role === 'admin' && select.value !== 'admin' ? ' Invitations and reset links they issued will stop working.' : '';
      if (!confirm(`Change ${member.name}’s role to ${roles[select.value]}? Their open connections will close and their pending password reset will expire.${warning}`)
          || !await submit(select, 'role', { id: member.id, role: select.value })) select.value = member.role;
    };
    actions.append(select);
    button(actions, 'Reset Password…', 'reset', member.id, `Create a password reset link for ${member.email}? This replaces any previous link. Using it signs them out and revokes all their tokens.`);
    const warning = member.role === 'admin' ? ' Invitations and reset links they issued will stop working.' : '';
    button(actions, 'Remove…', 'remove', member.id, `Remove ${member.email} from this fleet and revoke their tokens?${warning}`);
  }
}

function drawTokens(tokens) {
  tokenSettings = {
    owner: profile.id, role: profile.role, items: tokens.slice().reverse(),
    create: (control, fields) => {
      if (fields.administrator && profile.role !== 'admin') return Promise.resolve(false);
      return submit(control, fields.administrator ? 'administrator_token' : 'token', fields);
    },
    revoke: (control, id) => submit(control, 'revoke', { id }),
  };
  if (enhancedTokens) return;
  const list = byId('token-list');
  list.replaceChildren();
  if (!tokens.length) list.append('No tokens yet.');
  for (const token of tokens) {
    const expiry = token.expired ? 'Expired' : token.expires ? `Expires ${date(token.expires)}` : 'No expiration';
    const access = token.host ? 'Mac' : token.devices ? 'View and control virtual devices' : token.write && profile.role !== 'viewer' ? 'View and write builds' : 'View';
    const actions = row(list, token.name, `${access} · ${expiry}`);
    button(actions, 'Revoke…', 'revoke', token.id, `Revoke the token “${token.name}”? This cannot be undone.`);
  }
}

const hookForm = byId('hook-form');
let editingHook = null;
let hookGeneration = 0;

function editHook(hook) {
  editingHook = hook;
  hookForm.reset();
  byId('hook-title').textContent = hook ? 'Edit Webhook' : 'Add Webhook';
  byId('save-hook').textContent = hook ? 'Save' : 'Add Webhook';
  byId('cancel-hook').hidden = !hook;
  byId('hook-clear').hidden = !hook?.has_secret;
  hookForm.elements.signing.disabled = false;
  hookForm.elements.signing.placeholder = hook?.has_secret ? 'Leave blank to keep the existing secret' : 'Optional';
  if (hook) {
    hookForm.elements.url.value = hook.url;
    hookForm.elements.delivery.value = hook.enabled ? 'enabled' : 'paused';
    hookForm.elements.url.focus();
  }
}

async function hooks(method = 'GET', id, fields) {
  const response = await accountFetch(`/api/v1/webhooks${id ? `/${id}` : ''}`, {
    method,
    ...(fields ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(fields) } : {}),
  });
  const result = await response.json();
  if (!response.ok) throw new Error(result.error || 'Couldn’t load webhooks.');
  return result;
}

let pendingHookChange = null;
async function requestHooks(method, id, fields) {
  if (method === 'GET') {
    await pendingHookChange?.catch(() => {});
    return hooks();
  }
  if (pendingHookChange) throw new Error('Wait for the current webhook change to finish.');
  pendingHookChange = hooks(method, id, fields);
  try { return await pendingHookChange; }
  finally { pendingHookChange = null; }
}

async function drawHooks() {
  const serial = ++hookGeneration;
  const list = byId('hook-list');
  try {
    const items = await hooks();
    if (serial !== hookGeneration) return;
    list.replaceChildren();
    if (!items.length) list.append('No review webhooks yet.');
    for (const hook of items) {
      const detail = `${hook.enabled ? 'Enabled' : 'Paused'} · ${hook.has_secret ? 'Signed' : 'Unsigned'} · Added ${date(hook.created_at)}`;
      const actions = row(list, hook.url, detail);
      const edit = document.createElement('button');
      edit.textContent = 'Edit';
      edit.onclick = () => editHook(hook);
      const remove = document.createElement('button');
      remove.textContent = 'Delete…';
      remove.className = 'failure';
      remove.onclick = () => {
        if (confirm(`Stop sending reviews to ${hook.url} and delete this webhook?`)) changeHook('DELETE', hook.id);
      };
      actions.append(edit, remove);
    }
  } catch (error) {
    if (serial === hookGeneration) list.textContent = error.message;
  }
}

async function changeHook(method, id, fields) {
  if (busy) return;
  busy = true;
  byId('save-hook').disabled = true;
  try {
    await hooks(method, id, fields);
    editHook(null);
    announce('Saved.');
    await drawHooks();
  } catch (error) { announce(error.message, true); }
  finally { byId('save-hook').disabled = busy = false; }
}

byId('cancel-hook').onclick = () => editHook(null);
hookForm.elements.removeSigning.onchange = event => {
  hookForm.elements.signing.disabled = event.target.checked;
  hookForm.elements.signing.value = '';
};
hookForm.onsubmit = event => {
  event.preventDefault();
  const values = new FormData(hookForm);
  const fields = { url: values.get('url'), enabled: values.get('delivery') === 'enabled' };
  if (values.has('removeSigning')) fields.secret = null;
  else if (values.get('signing')) fields.secret = values.get('signing');
  changeHook(editingHook ? 'PATCH' : 'POST', editingHook?.id, fields);
};

const videoForm = byId('video-form');
let videoGeneration = 0;
let videoPolicy;

function videoSize(bytes) {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let index = 0;
  while (bytes >= 1024 && index < units.length - 1) { bytes /= 1024; index++; }
  return `${Number(bytes.toFixed(1))} ${units[index]}`;
}

function enableVideoForm(ready) {
  for (const control of videoForm.elements) control.disabled = !ready;
}

async function loadVideoPolicy(saved = false) {
  if (profile?.role !== 'admin' || location.hash !== '#defaults') return;
  const current = ++videoGeneration;
  videoPolicy = null;
  enableVideoForm(false);
  const usage = byId('video-usage');
  const meter = byId('video-meter');
  usage.textContent = 'Checking storage…';
  meter.hidden = byId('video-refresh').hidden = true;
  byId('video-space').textContent = '';
  try {
    const response = await accountFetch('/api/v1/settings');
    const data = await response.json();
    if (current !== videoGeneration) return;
    if (!response.ok) throw new Error(data.error || 'Couldn’t load video settings.');
    const { video_pass_retention_days: days, video_storage_cap_mb: limit,
      video_usage_bytes: used, video_effective_cap_bytes: effective } = data;
    if (![days, limit, used, effective].every(value => Number.isSafeInteger(value) && value >= 0)
        || days > 365 || limit < 100 || limit > 10485760 || effective > limit * 1024 ** 2) {
      throw new Error('The hub returned invalid video settings.');
    }
    videoPolicy = { days, limit };
    videoForm.elements.days.value = days;
    videoForm.elements.limit.value = limit;
    usage.textContent = `${saved ? 'Saved. ' : ''}${videoSize(used)} used of ${videoSize(limit * 1024 ** 2)}.`;
    meter.max = limit * 1024 ** 2;
    meter.value = Math.min(used, meter.max);
    meter.hidden = false;
    byId('video-space').textContent = effective < meter.max
      ? `The hub’s disk reserve limits video storage to ${videoSize(effective)} right now.`
      : 'The hub reserves at least 1 GiB or 10% of disk space, whichever is larger.';
    enableVideoForm(true);
  } catch (error) {
    if (current !== videoGeneration) return;
    usage.textContent = error.message;
    byId('video-refresh').hidden = false;
  }
}

byId('video-refresh').onclick = () => loadVideoPolicy();
videoForm.onsubmit = async event => {
  event.preventDefault();
  if (!videoPolicy || busy || profile?.role !== 'admin' || location.hash !== '#defaults') return;
  const days = videoForm.elements.days.valueAsNumber;
  const limit = videoForm.elements.limit.valueAsNumber;
  if ((days < videoPolicy.days || limit < videoPolicy.limit)
      && !confirm('Reducing these limits may permanently delete existing flow videos. Save changes?')) return;
  busy = true;
  const current = ++videoGeneration;
  enableVideoForm(false);
  try {
    const response = await accountFetch('/api/v1/settings', { method: 'PATCH', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ video_pass_retention_days: days, video_storage_cap_mb: limit }) });
    const result = await response.json();
    if (!response.ok || !result.ok) throw new Error(result.error || 'Couldn’t save video settings.');
    if (current === videoGeneration) await loadVideoPolicy(true);
  } catch (error) {
    if (current === videoGeneration) {
      byId('video-usage').textContent = error.message;
      enableVideoForm(true);
    }
  } finally { busy = false; }
};

/** Who each tab is for, to say so when a link opens one the person's role does not include. */
const tabAudience = { '#hub': 'Hub settings are only for administrators.', '#team': 'Team is only for administrators.', '#defaults': 'Defaults are only for administrators.',
  '#hooks': 'Webhooks are not available to Viewers.' };
let roleNote = '';

function showTab() {
  if (!profile || linkAction || confirmAddress || terminalPage) return;
  const tabs = byId('tabs').querySelectorAll('a');
  const selected = Array.from(tabs).find(tab => !tab.hidden && tab.hash === location.hash) || tabs[0];
  const refused = Array.from(tabs).find(tab => tab.hidden && tab.hash === location.hash && tabAudience[tab.hash]);
  const note = refused ? `${tabAudience[refused.hash]} Your role is ${roles[profile.role]}. Showing ${selected.textContent} instead.` : '';
  if (note) announce(roleNote = note);
  else if (roleNote && byId('message').textContent === roleNote) {
    announce('');
    roleNote = '';
  }
  if (selected.hash === '#defaults') loadVideoPolicy();
  else { videoGeneration++; videoPolicy = null; }
  if (selected.hash === '#hooks' && !enhancedHooks) drawHooks();
  else { hookGeneration++; editHook(null); byId('hook-list').replaceChildren(); }
  for (const tab of tabs) {
    byId(tab.hash.slice(1)).hidden = tab !== selected;
    if (tab === selected) tab.setAttribute('aria-current', 'page');
    else tab.removeAttribute('aria-current');
  }
  publishSettings();
}

function drawGrace(policy) {
  const section = byId('disconnect-policy');
  section.hidden = !policy;
  gracePolicy = null;
  if (!policy) return;
  const seconds = policy.seconds ?? policy.default;
  const custom = policy.seconds !== null;
  byId('disconnect-default').textContent = `10–86,400 seconds. Hub default: ${policy.default} s${custom ? '.' : ' (in use).'}`;
  gracePolicy = { seconds, custom, save: (control, value) => value === null
    ? submit(control, 'reset_disconnect_grace', {}) : submit(control, 'disconnect_grace', { seconds: value }) };
  if (enhancedGrace) return;
  const form = byId('disconnect-form');
  form.elements.seconds.value = seconds;
  bind(form, 'disconnect_grace', values => ({ seconds: Number(values.seconds) }));
  const reset = byId('disconnect-reset');
  reset.hidden = !custom;
  reset.onclick = () => gracePolicy.save(reset, null);
}

async function load() {
  const data = await request();
  profile = data.profile;
  pendingAddress = data.email_change;
  addressRequests = data.email_changes ?? [];
  proxyLinked = !!data.linkedSignIns?.length;
  signOutUrl = companyUrl(data.signOutUrl);
  company = Array.isArray(data.linkedSignIns) ? {
    links: data.linkedSignIns, proxySession: data.proxySession === true,
    change: async (action, password) => {
      await proxyRequest({ action, password });
      await load();
    },
  } : null;
  byId('company').hidden = true;
  emailDelivery = profile?.role === 'admin' && !!data.members && data.email_delivery === true;
  byId('invite-delivery').hidden = !emailDelivery;
  byId('invite-email-link').checked = false;
  const toggle = byId('capture-toggle');
  byId('manual-capture').hidden = !data.member_id || typeof data.manual_capture !== 'boolean';
  toggle.setAttribute('aria-checked', String(data.manual_capture === true));
  const feedback = byId('capture-feedback');
  feedback.textContent = '';
  toggle.onclick = () => {
    feedback.textContent = '';
    return submit(toggle, 'manual_capture', { member: data.member_id, enabled: !data.manual_capture }, false,
      message => { feedback.textContent = message; });
  };
  otherSessions = data.other_sessions ?? 0;
  if (!profile || linkAction) { entry(data); return; }
  if (terminalPage) { await terminalSignIn(); return; }
  if (confirmAddress) { showAddressConfirmation(); return; }
  byId('tabs').hidden = false;
  byId('tabs').querySelector('[href="#team"]').hidden = !data.members;
  byId('tabs').querySelector('[href="#defaults"]').hidden = profile.role !== 'admin';
  byId('tabs').querySelector('[href="#hub"]').hidden = !enhancedHub || profile.role !== 'admin';
  byId('tabs').querySelector('[href="#tokens"]').hidden = false;
  byId('tabs').querySelector('[href="#hooks"]').hidden = profile.role === 'viewer';
  byId('title').textContent = 'Settings';
  byId('identity').textContent = `${profile.email} · ${roles[profile.role]}`;
  byId('profile-form').elements.name.value = profile.name;
  workspaceName = data.workspace;
  byId('workspace-form').elements.name.value = workspaceName;
  byId('workspace-logo-settings').hidden = !Object.hasOwn(data, 'logo');
  drawLogo(data.logo);
  drawGrace(profile.role === 'admin' ? data.disconnect_grace : null);
  for (const option of tokenForm.elements.access.options) {
    option.disabled = option.value === 'host' ? profile.role !== 'admin' : option.value !== 'view' && profile.role === 'viewer';
  }
  if (tokenForm.elements.access.selectedOptions[0]?.disabled) tokenForm.elements.access.value = 'view';
  drawTeam(data.members || []);
  drawPendingLinks(data.invitations || [], data.password_resets || [], data.members || []);
  drawTokens(data.tokens);
  showTab();
}

for (const action of ['profile', 'password', 'workspace']) bind(byId(`${action}-form`), action);
const inviteEmail = byId('invite-email-link');
byId('invite-form').elements.email.oninput = () => { inviteEmail.checked = false; };
bind(byId('invite-form'), 'invite', values => {
  const choice = emailChoice(inviteEmail.checked);
  inviteEmail.checked = false;
  return { ...values, ...choice };
});
roleOptions(byId('invite-form').elements.role, 'qa');
const tokenForm = byId('token-form');
tokenForm.elements.access.onchange = () => { byId('devices-hint').hidden = tokenForm.elements.access.value !== 'devices'; };
tokenForm.addEventListener('reset', () => {
  byId('devices-hint').hidden = byId('expiry-hint').hidden = true;
  byId('days').hidden = tokenForm.elements.days.disabled = true;
});
tokenForm.elements.lifetime.onchange = () => {
  const lifetime = tokenForm.elements.lifetime.value;
  byId('days').hidden = tokenForm.elements.days.disabled = lifetime !== 'custom';
  byId('expiry-hint').hidden = lifetime !== 'never';
};
bind(tokenForm, 'token', ({ name, lifetime, days, access }) => ({
  name, days: lifetime === 'never' ? null : Number(days || lifetime), host: access === 'host', write: access === 'write', devices: access === 'devices',
}));
byId('sign-out').onclick = () => submit(byId('sign-out'), 'leave', {}, true);
addEventListener('hashchange', showTab);
load().catch(error => announce(error.message, true)).finally(() => { byId('loading').hidden = true; });

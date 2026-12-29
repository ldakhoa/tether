'use strict';

buildLibrary = (() => {
  const get = id => document.getElementById(id);
  const dialog = get('library-dialog');
  const fields = get('library-fields');
  const search = get('release-search');
  const filter = get('review-filter');
  const commentForm = get('comment-form');
  const reviews = ['Backlog', 'In Progress', 'Done', 'Rejected'];
  const systems = { ios: 'iOS', android: 'Android' };
  const dates = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  let apps = [];
  let selected = null;
  let current = null;
  let editable = false;
  let member = null;
  let role = null;
  let page = 0;
  let generation = 0;
  let submit = null;
  let debounce;
  let snapshot = null;
  let testing = null;
  let transfer = null;
  let deletionDialog = null;
  let takeDrop = null;
  let maxBuildBytes = 0;
  let maxUnpackedBytes = 0;
  const cancel = get('library-cancel');
  const progress = get('build-progress');
  const percent = get('build-percent');

  const date = seconds => dates.format(new Date(seconds * 1000));
  const bytes = count => count < 1024 * 1024 ? `${Math.ceil(count / 1024)} KB` : size(count);
  const uploadSize = count => count % 1048576 === 0 ? `${count / 1048576} MiB` : `${count.toLocaleString()} bytes`;
  const title = build => [systems[build.platform], build.version_name, build.build_number && `(${build.build_number})`, build.version_label].filter(Boolean).join(' · ');
  const address = build => `/?build=${build.id}#builds`;
  const feedback = (text, failed = false, target = 'library-message') => {
    get(target).textContent = text;
    get(target).className = failed ? 'detail failure' : 'detail';
  };

  async function api(path, method = 'GET', data, signal) {
    // Closing a dialog can stop a read. A confirmed schedule change may already
    // have reached the hub, so discard only its late reply.
    const options = { method, cache: 'no-store', signal: method === 'GET' ? signal : undefined };
    if (data instanceof FormData) options.body = data;
    else if (data) {
      options.headers = { 'Content-Type': 'application/json' };
      options.body = JSON.stringify(data);
    }
    const response = await fetch(`/api/v1/${path}`, options);
    if (response.status === 401) {
      if (!signal?.aborted) await signedOut(response);
      throw new Error('Sign in to open the library.');
    }
    if (!response.ok) {
      const error = new Error(await errorText(response, 'The library didn’t respond. Try again.'));
      error.status = response.status;
      throw error;
    }
    if (response.headers?.get('tether-build-file') === 'unavailable') {
      return { ...await response.json(), fileUnavailable: true };
    }
    return response.json();
  }

  const option = (value, label) => {
    const item = element('option', '', label);
    item.value = value;
    return item;
  };
  for (const status of reviews) filter.append(option(status, status));

  function field(name, label, value = '', choices, parent = fields) {
    const wrapper = element('label', '', label);
    const control = element(choices ? 'select' : 'input');
    control.name = name;
    if (choices) {
      for (const [key, text] of choices) control.append(option(key, text));
    } else {
      control.maxLength = 100;
      control.autocomplete = 'off';
    }
    control.value = value ?? '';
    wrapper.append(control);
    parent.append(wrapper);
    return control;
  }

  function present(heading, action, handler) {
    clearDeletionDialog();
    transfer?.abort();
    resetControls();
    submit = handler;
    get('library-dialog-title').textContent = heading;
    get('library-submit').hidden = !handler;
    get('library-submit').textContent = action;
    get('library-submit').className = action === 'Delete' ? 'destructive' : 'primary';
    fields.replaceChildren();
    takeDrop = null;
    get('library-scroll').scrollTop = 0;
    feedback('', false, 'library-feedback');
    if (!dialog.open) dialog.showModal();
  }

  function resetControls() {
    if (transfer) get('library-submit').hidden = false;
    get('library-scroll').hidden = false;
    transfer = null;
    fields.disabled = get('library-submit').disabled = cancel.disabled = false;
    get('build-filename').textContent = '';
    get('build-filename').hidden = true;
    get('build-transfer').hidden = true;
    cancel.textContent = 'Cancel';
  }

  const linkHint = 'Enter a direct HTTPS link to a build on a public host.';
  function buildURL(value) {
    let url;
    try { url = new URL(value); } catch { throw new Error(linkHint); }
    if (url.protocol !== 'https:' || url.port || url.username || url.password || url.hash ||
      !/\.[a-z]+$/.test(url.hostname) || /\.(localhost|local|internal|arpa)$/.test(url.hostname) ||
      url.href.length > 8192) throw new Error(linkHint);
    if (url.pathname.endsWith('/')) throw new Error('Link to a file. For an .app folder, zip it first.');
    return url;
  }

  const types = /\.(zip|tar\.gz|tgz|ipa|apk)$/i;
  const tooLarge = count => maxBuildBytes > 0 && count > maxBuildBytes;
  const overLimit = () => `This build exceeds the hub’s limit of ${uploadSize(maxBuildBytes)}. Choose a smaller build.`;
  /** Why a file can't be a build, before it is sent. The hub checks what is in it. */
  function refusal(file) {
    if (/\.app$/i.test(file.name)) return `This browser can’t read ${file.name}. Compress it in Finder and choose the ZIP.`;
    if (/\.aab$/i.test(file.name)) return 'An .aab can’t be installed on a device. Choose the APK instead.';
    if (!types.test(file.name)) return 'Choose an iOS app in a .zip, .tar.gz or .tgz, a signed .ipa, or an Android .apk.';
    if (!file.size) return 'This file is empty. Choose another build.';
    return tooLarge(file.size) ? overLimit() : null;
  }

  function uploadBuild(form) {
    if (form.has('url') && form.has('file')) throw new Error('Choose either a build file or a URL.');
    const link = form.has('url') ? buildURL(form.get('url')) : null;
    const file = form.get('file');
    if (link) form.set('url', link.href);
    else if (!file?.size) throw new Error('Choose a nonempty build file.');
    if (!link && tooLarge(file.size)) throw new Error(overLimit());
    return new Promise((resolve, reject) => {
      const request = new XMLHttpRequest();
      request.open('POST', '/api/v1/builds');
      request.responseType = 'json';
      request.timeout = 21 * 60 * 1000;
      transfer = request;
      let sent = !!link;
      const uncertain = 'Check Builds before retrying. The hub may have saved this build.';
      const checking = () => {
        if (request !== transfer || sent) return;
        sent = true;
        progress.removeAttribute('value');
        percent.textContent = '';
        cancel.textContent = 'Stop waiting';
        feedback('Uploaded. The hub is checking the build. It may still be added if you stop waiting.', false, 'library-feedback');
      };
      request.upload.onprogress = event => {
        if (request !== transfer || sent || !event.lengthComputable || !event.total) return;
        if (event.loaded >= event.total) return checking();
        const value = Math.floor(event.loaded * 100 / event.total);
        progress.value = value;
        percent.textContent = `${value}%`;
      };
      request.upload.onload = checking;
      request.onload = () => {
        if (request !== transfer) return;
        const result = request.response;
        if (request.status === 401) {
          void signedOut({ json: async () => result });
          reject(new Error('Sign in to upload a build.'));
        } else if (request.status < 200 || request.status >= 300) {
          const fallback = request.status === 413 ? 'This build exceeds the upload limit.' : `Upload failed (HTTP ${request.status}). ${uncertain}`;
          reject(new Error(typeof result?.error === 'string' ? result.error : fallback));
        } else if (!Number.isSafeInteger(result?.id) || result.id <= 0) {
          reject(new Error(`Missing build confirmation. ${uncertain}`));
        } else resolve({ build: result });
      };
      request.onerror = () => reject(new Error(`Connection lost. ${uncertain}`));
      request.ontimeout = () => reject(new Error(`Upload timed out. ${uncertain}`));
      request.onabort = () => {
        if (sent) reject(new Error(`Stopped waiting. ${uncertain}`));
        else resolve({ cancelled: true });
      };
      fields.disabled = true;
      get('library-scroll').hidden = get('library-submit').hidden = true;
      get('build-filename').textContent = link ? link.hostname : file.name;
      get('build-filename').hidden = false;
      cancel.textContent = link ? 'Stop waiting' : 'Cancel upload';
      get('build-transfer').hidden = false;
      progress.removeAttribute('value');
      percent.textContent = '';
      feedback(link ? 'The hub is downloading and checking the build. It may finish if you stop waiting.'
        : `Uploading ${uploadSize(file.size)}…`, false, 'library-feedback');
      cancel.focus();
      request.send(form);
    });
  }

  function closeDialog() {
    clearDeletionDialog();
    // Remove signed links synchronously, including when another account takes over.
    fields.replaceChildren();
    takeDrop = null;
    dialog.close();
  }
  cancel.onclick = () => transfer ? transfer.abort() : closeDialog();
  dialog.oncancel = event => {
    if (get('library-submit').disabled) event.preventDefault();
    else {
      clearDeletionDialog();
      fields.replaceChildren();
      takeDrop = null;
    }
    transfer?.abort();
  };
  get('library-form').onsubmit = async event => {
    event.preventDefault();
    if (!submit || get('library-submit').disabled) return;
    const operation = submit;
    const form = new FormData(event.currentTarget);
    get('library-submit').disabled = true;
    cancel.disabled = !form.has('file') && !form.has('url');
    if (cancel.disabled) feedback('Saving…', false, 'library-feedback');
    try {
      const result = await operation(form);
      if (submit !== operation) return;
      if (result?.cancelled) {
        feedback('Upload cancelled. Your file and settings are still here.', false, 'library-feedback');
        return;
      }
      closeDialog();
      if (result?.removed) {
        if (current?.id !== result.removed || get('builds').hidden) return;
        page = 0;
        history.replaceState(null, '', `/?app=${current.app_id}#builds`);
        if (await load()) {
          feedback(`Build #${result.removed} deleted.`);
          get('app-title').tabIndex = -1;
          get('app-title').focus();
        }
      } else if (result?.build) {
        const { id } = result.build;
        void navigate(result.build).then(() => {
          if (current?.id !== id || get('builds').hidden) return;
          feedback(`Build added to ${current.name}.`);
          get('library-message').className = 'detail success';
        });
      } else if (result?.review) await load();
      else {
        selected = result?.app ?? selected;
        page = 0;
        await load();
      }
    } catch (error) {
      if (submit === operation) feedback(error.message, true, 'library-feedback');
    } finally {
      if (submit === operation) resetControls();
    }
  };

  function buildSource() {
    // Keep the native file input as the single source for the picker, drop target and FormData.
    const area = element('label', 'build-drop');
    const file = element('input');
    file.type = 'file';
    file.name = 'file';
    file.accept = '.zip,.tar.gz,.tgz,.ipa,.apk';
    file.required = true;
    file.setAttribute('aria-label', 'iOS app, signed IPA or Android package');
    file.setAttribute('aria-describedby', 'build-formats');
    const icon = svg('svg', { width: 22, height: 22, viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor',
      'stroke-width': 1.6, 'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': true });
    const path = svg('path');
    icon.append(path);
    const caption = element('span', 'build-caption');
    const info = element('span', 'detail');
    let packing = null;
    info.id = 'build-formats';
    const limit = maxBuildBytes ? ` · Up to ${uploadSize(maxBuildBytes)}` : '';
    function describe() {
      const selected = file.files?.[0];
      if (packing) {
        caption.textContent = packing.name;
        info.textContent = 'Preparing the app for upload…';
        const working = element('progress');
        working.setAttribute('aria-label', 'Preparing the app');
        info.append(working);
      } else if (selected) {
        path.setAttribute('d', 'M6 3h8l4 4v14H6z M14 3v5h4 M9 14l2 2 4-5');
        caption.textContent = selected.name;
        caption.dir = 'auto';
        info.textContent = `${bytes(selected.size)} · `;
        info.append(element('span', 'build-browse', 'Change file'));
      } else {
        path.setAttribute('d', 'M12 15V3m-5 5 5-5 5 5 M4 15v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3');
        caption.textContent = 'Drop a build here or ';
        caption.append(element('span', 'build-browse', 'browse'));
        info.textContent = `.app, .zip, .tar.gz, .tgz, .ipa or .apk${limit}`;
      }
    }
    file.onchange = () => {
      packing = null;
      const problem = file.files?.[0] ? refusal(file.files[0]) : null;
      if (problem) file.value = '';
      feedback(problem ?? '', !!problem, 'library-feedback');
      describe();
    };
    async function packApp(folder) {
      packing = folder;
      file.value = '';
      feedback('', false, 'library-feedback');
      describe();
      let packed = null;
      let problem = null;
      try {
        packed = await appArchive.pack(folder, count => maxUnpackedBytes > 0 && count > maxUnpackedBytes);
        if (!packed) problem = `${folder.name} exceeds the hub’s limit of ${uploadSize(maxUnpackedBytes)} for an unpacked app. Choose a smaller build.`;
        else if (tooLarge(packed.size)) problem = overLimit();
      } catch {
        problem = `Couldn’t read ${folder.name}. Compress it in Finder and choose the ZIP.`;
      }
      // Another file was chosen, or the dialog closed, in the meantime.
      if (packing !== folder || !area.isConnected) return;
      packing = null;
      if (!problem) {
        const chosen = new DataTransfer();
        chosen.items.add(packed);
        file.files = chosen.files;
      }
      feedback(problem ?? '', !!problem, 'library-feedback');
      describe();
    }
    function take(dropped) {
      if (fields.disabled) return;
      const files = dropped.files;
      if (files.length !== 1) {
        feedback('Drop one build file at a time.', true, 'library-feedback');
        return;
      }
      if (file.disabled) choose(false);
      const entry = dropped.items?.[0]?.webkitGetAsEntry?.();
      if (entry?.isDirectory) {
        if (/.\.app$/i.test(entry.name)) void packApp(entry);
        else feedback('This is a folder. Drop the .app inside it, or a build file.', true, 'library-feedback');
        return;
      }
      const problem = refusal(files[0]);
      if (problem) {
        feedback(problem, true, 'library-feedback');
        return;
      }
      file.files = files;
      file.onchange();
    }
    takeDrop = take;
    area.ondragover = event => {
      event.preventDefault();
      if (!fields.disabled) area.setAttribute('data-dragging', '');
    };
    area.ondragleave = () => area.removeAttribute('data-dragging');
    area.ondrop = event => {
      event.preventDefault();
      area.removeAttribute('data-dragging');
      take(event.dataTransfer);
    };
    file.oninvalid = event => {
      event.preventDefault();
      feedback(packing ? `Wait until ${packing.name} is ready.` : 'Choose a build file to upload.', true, 'library-feedback');
      file.focus();
    };
    describe();
    area.append(icon, caption, info, file);
    const choices = element('div', 'build-source');
    choices.setAttribute('role', 'group');
    choices.setAttribute('aria-label', 'Build source');
    const fromFile = button('File', true, () => choose(false));
    const fromURL = button('From URL', true, () => choose(true));
    fromFile.className = fromURL.className = 'build-source-choice';
    choices.append(fromFile, fromURL);
    const remote = element('div', 'build-url');
    const url = field('url', 'Build URL', '', null, remote);
    url.type = 'url';
    url.maxLength = 8192;
    url.spellcheck = false;
    url.autocapitalize = 'none';
    url.placeholder = 'https://example.com/Notes.app.zip';
    url.setAttribute('aria-describedby', 'build-url-hint');
    const hint = element('span', 'detail', `Use a direct HTTPS link to an iOS app archive, signed IPA or APK${limit}.`);
    hint.id = 'build-url-hint';
    remote.append(hint);
    url.oninput = () => feedback('', false, 'library-feedback');
    url.oninvalid = event => {
      event.preventDefault();
      feedback(linkHint, true, 'library-feedback');
      url.focus();
    };
    // Only the active source can validate or enter FormData. Keep the other
    // draft for switching back, then discard signed links on dismissal.
    function choose(link) {
      area.inert = file.disabled = link;
      remote.inert = url.disabled = !link;
      url.required = link;
      file.required = !link;
      fromFile.setAttribute('aria-pressed', String(!link));
      fromURL.setAttribute('aria-pressed', String(link));
      get('library-submit').textContent = link ? 'Import' : 'Upload';
      feedback('', false, 'library-feedback');
      (link ? url : file).focus();
    }
    fields.append(choices, area, remote);
    choose(false);
  }

  function editBuild(build) {
    present(build ? 'Edit Build' : 'Upload Build', build ? 'Save' : 'Upload', async form => {
      if (!build) return uploadBuild(form);
      await api(`builds/${build.id}`, 'PATCH', Object.fromEntries(form));
      return { review: !!current };
    });
    const properties = build ? fields : element('div', 'build-properties');
    if (!build) {
      buildSource();
      fields.append(properties);
      // The open app is not preselected: a build with a new identifier would be added to it for good.
      field('app_id', 'App', '', [['', 'Detect from the build'], ...apps.filter(app => !app.unassigned).map(app => [app.id, app.name])], properties);
    }
    field(build ? 'status_label' : 'status', 'Review', build?.status_label, [['', 'Not set'], ...reviews.map(status => [status, status])], properties);
    field(build ? 'version_label' : 'label', 'Label', build?.version_label).placeholder = 'Branch or environment';
    const overrides = build ? fields : element('details', 'build-overrides');
    if (!build) {
      overrides.append(element('summary', '', 'Version and build number'));
      fields.append(overrides);
    }
    const versions = element('div', 'build-properties');
    overrides.append(versions);
    for (const [key, label] of [['version_name', 'Version'], ['build_number', 'Build number']]) {
      const original = build?.binary[key];
      const input = field(key, label, build?.[key] !== original ? build?.[key] : '', undefined, versions);
      input.placeholder = original || 'Use the file’s value';
      if (original) input.parentElement.append(element('span', 'detail', `In the file: ${original}`));
    }
    overrides.append(element('p', 'detail', 'Changes apply only to this library. Leave blank to use the values from the file.'));
  }

  const upload = () => editBuild(null);
  get('upload-build').onclick = upload;

  // A file dropped beside the drop area would otherwise make the browser leave the page.
  const accepts = event => !get('builds').hidden && (dialog.open || !get('upload-build').hidden)
    && !!event.dataTransfer?.types?.includes('Files');
  const highlight = on => get('builds').toggleAttribute('data-dragging', on);
  document.addEventListener('dragover', event => {
    if (event.defaultPrevented || !accepts(event)) return;
    event.preventDefault();
    highlight(!dialog.open);
  });
  document.addEventListener('dragleave', event => { if (!event.relatedTarget) highlight(false); });
  document.addEventListener('drop', event => {
    highlight(false);
    if (event.defaultPrevented || !accepts(event)) return;
    event.preventDefault();
    if (!dialog.open) upload();
    takeDrop?.(event.dataTransfer);
  });
  get('add-app').onclick = () => {
    present('Add App', 'Add', async form => ({ app: (await api('apps', 'POST', Object.fromEntries(form))).id }));
    field('name', 'Name').required = true;
    field('bundle_id_key', 'Bundle identifier or package name').required = true;
    field('platform', 'Platform', 'ios', [...Object.entries(systems), ['both', 'Both']]);
  };

  function move(app, platform, canSplit, destinations) {
    present(`Move ${systems[platform]} Builds`, 'Move', async form => {
      const target = form.get('target');
      if (target) {
        await api(`apps/${target}/merge`, 'POST', { fromAppId: app.id, platform });
        return { app: Number(target) };
      }
      return { app: (await api(`apps/${app.id}/split`, 'POST', { name: form.get('name'), platform })).appId };
    });
    const choices = destinations.map(other => [other.id, other.name]);
    if (canSplit) choices.push(['', 'New app']);
    const target = field('target', 'Destination', choices[0][0], choices);
    const name = field('name', 'New app name', `${app.name} ${systems[platform]}`);
    name.required = true;
    target.onchange = () => { name.parentElement.hidden = name.disabled = !!target.value; };
    target.onchange();
    fields.append(element('p', 'detail', `Moves the identifier and all ${systems[platform]} builds, including comments and recordings. If ${app.name} is empty, it will be removed.`));
  }

  get('manage-app').onclick = () => {
    const app = apps.find(item => item.id === selected);
    if (!app) return;
    present('Manage App', 'Save', async form => { await api(`apps/${app.id}`, 'PATCH', Object.fromEntries(form)); });
    field('name', 'Name', app.name).required = true;
    const platforms = Object.keys(systems).filter(key => app.bundle_ids[key] || app.build_platforms.includes(key));
    for (const platform of platforms) {
      const identifier = app.bundle_ids[platform];
      const destinations = apps.filter(other => !other.unassigned && other.id !== app.id && (!identifier || !other.bundle_ids[platform]));
      const canMove = !app.unassigned && !(identifier && app.bundle_ids.ios === app.bundle_ids.android);
      fields.append(element('div', 'detail', `${systems[platform]} · ${identifier || 'No identifier'}`));
      if (canMove && (destinations.length || platforms.length > 1)) {
        fields.append(button(`Move ${systems[platform]} Builds…`, true, () => move(app, platform, platforms.length > 1, destinations)));
      }
    }
    const remove = button('Delete App…', true, () => {
      present(`Delete ${app.name}?`, 'Delete', async () => {
        await api(`apps/${app.id}`, 'DELETE');
        selected = null;
      });
      fields.append(element('p', '', 'This immediately removes the app, all its builds, comments and recordings. This can’t be undone.'));
    });
    remove.className = 'destructive';
    fields.append(remove);
  };

  function compatible(build, device) {
    if (build.target === 'device') return false;
    return build.platform === 'ios' ? ['iOS', 'iPadOS'].includes(device.platform) && device.kind === 'simulator'
      : build.platform === 'android' && ['android', 'Android'].includes(device.platform) && device.kind === 'emulator';
  }

  function buildDevice(device, host, fleet) {
    const status = deviceStatus(device, host, fleet.member_id, fleet.now);
    const session = status.tone === 'mine' ? device.session : null;
    const expired = session?.state === 'waiting' && Number.isFinite(session.until) &&
      session.until <= (fleet.now ?? sessionReportTime / 1000) + (Date.now() - sessionReportTime) / 1000;
    return {
      status: expired ? { text: 'Session expiry pending', tone: 'off' } : status,
      available: !expired && !['held', 'off'].includes(availabilityOf(status)),
      sessionId: session?.id,
    };
  }

  function picker() {
    const choice = testing;
    const fleet = lastFleet;
    if (!choice || !fleet?.accounts || fleet.page === false) return null;
    const { build, hostId, words, version, allHosts } = choice;
    const now = fleet.now ?? Date.now() / 1000;
    const accepts = device => compatible(build, device);
    const change = next => {
      if (testing !== choice) return;
      testing = next;
      publishDashboard();
    };
    const base = {
      id: build.id, title: `${build.name} · ${title(build)}`, close: () => change(null),
      select: id => change({ build, hostId: id, words: '', version: '' }),
    };
    if (hostId === null && !allHosts) {
      const hosts = [];
      for (const host of fleet.hosts) {
        const result = findDevices({ ...fleet, hosts: [host] }, { words: '', version: '' }, accepts);
        if (!result.count) continue;
        const card = cardModel(host, now);
        const available = result.groups.reduce((count, group) =>
          count + group.entries.filter(({ device }) => buildDevice(device, host, fleet).available).length, 0);
        const blocked = card.browserDisabled || (card.over && !available);
        hosts.push({ ...card, id: host.id, name: host.name, blocked, available, compatible: result.count,
          note: card.browserDisabled ? 'Reserved for automation' : blocked ? overloadText(host) : card.note });
      }
      return { ...base, hosts,
        select: id => {
          if (lastFleet === fleet && hosts.some(host => host.id === id && !host.blocked)) base.select(id);
        },
        browse: () => {
          if (lastFleet === fleet && hosts.length) change({ ...choice, allHosts: true });
        },
      };
    }
    const host = fleet.hosts.find(item => item.id === hostId && item.connected);
    const result = findDevices(allHosts ? fleet : { ...fleet, hosts: host ? [host] : [] }, { words, version }, accepts);
    if (version && !result.versions.includes(version)) result.versions.push(version);
    return {
      ...base, host: allHosts ? 'All Macs' : host?.name ?? null, words, version,
      versions: result.versions.map(value => ({ value, label: versionLabel(value) })),
      find: (words, version) => change({ ...choice, words, version }),
      groups: result.groups.map(group => ({
        key: group.key, label: group.label,
        entries: group.entries.map(({ device, host }) => {
          const { status, available, sessionId } = buildDevice(device, host, fleet);
          return {
            key: JSON.stringify([host.id, device.id]), name: device.name, platform: device.platform, host: host.name, available,
            model: device.model, state: device.state, factor: formFactor(device),
            detail: deviceDetail(host, device), status, waiting: startText(device, host, fleet.member_id),
            favorite: !!device.favorite, toggleFavorite: null, edit: null,
            open: async () => {
              if (!available || testing !== choice || lastFleet !== fleet || busy || !buildDevice(device, host, fleet).available) return;
              change(null);
              await open(host, device, build.id, sessionId);
            },
          };
        }),
      })),
    };
  }

  function chooseDevice(build) {
    if (dashboardFeatures.buildPicker) {
      testing = { build, hostId: null, words: '', version: '' };
      publishDashboard();
      return;
    }
    present('Choose a Device', '', null);
    const fleet = lastFleet;
    const list = element('ul');
    const available = findDevices(fleet, { version: '', words: '' });
    for (const { entries } of available.groups) {
      for (const { device, host } of entries) {
        if (!compatible(build, device)) continue;
        const { status: state, available, sessionId } = buildDevice(device, host, fleet);
        const row = element('li');
        const text = element('div', 'device', device.name);
        text.append(element('div', 'detail', `${systemText(device)} · ${host.name}`), element('div', `status ${state.tone}`, state.text));
        row.append(text, button('Open', available, () => {
          if (busy || !buildDevice(device, host, fleet).available) return;
          dialog.close();
          open(host, device, build.id, sessionId);
        }));
        list.append(row);
      }
    }
    fields.append(element('p', 'detail', list.children.length
      ? 'Confirm installation on the device page. The Mac still asks for approval.'
      : `No matching ${systems[build.platform]} device is available.`), list);
  }

  function clearDeletionDialog() {
    if (!deletionDialog) return;
    deletionDialog.abort();
    deletionDialog = null;
    submit = null;
  }

  function reviewing(build) {
    return editable && current === build && snapshot?.review?.id === build.id && !get('builds').hidden
      && new URLSearchParams(location.search).get('build') === String(build.id);
  }

  async function previewDeletion(build) {
    if (!reviewing(build)) return;
    present(`Deletion preview for build #${build.id}`, '', null);
    cancel.textContent = 'Close';
    cancel.focus();
    feedback('Checking this build…', false, 'library-feedback');
    deletionDialog = new AbortController();
    const { signal } = deletionDialog;
    try {
      const result = await api(`builds/${build.id}/deletion-preview`, 'GET', undefined, signal);
      if (signal.aborted || !reviewing(build)) return;
      const fresh = result?.build;
      const keys = ['id', 'app_id', 'name', 'platform', 'bundle_id', 'target', 'uploaded_at', 'bytes',
        'version_name', 'build_number', 'version_label', 'status_label', 'delete_after'];
      if (!fresh || keys.some(key => fresh[key] !== build[key])
        || fresh.binary?.version_name !== build.binary.version_name || fresh.binary?.build_number !== build.binary.build_number) {
        throw new Error('This build changed. Reopen it to check the latest version.');
      }
      const counts = ['siblings', 'comments', 'images', 'recordings', 'runs', 'running', 'screenshots', 'videos', 'deliveries'];
      if (counts.some(key => !Number.isSafeInteger(result[key]) || result[key] < 0)
        || result.images > result.comments || result.running > result.runs || result.liveUse !== 'unknown') {
        throw new Error('Unable to read this deletion preview.');
      }
      const item = buildRow(build);
      const count = (n, noun) => `${n} ${noun}${n === 1 ? '' : 's'}`;
      const { siblings, comments, images, recordings, runs, running, screenshots, videos, deliveries } = result;
      fields.append(element('strong', '', `${build.name} · ${item.title}`),
        element('div', 'detail', `${item.status} · ${bytes(build.bytes)} archive`));
      if (item.original) fields.append(element('div', 'detail', item.original));
      if (item.deletion) fields.append(element('div', 'detail countdown', item.deletion));
      if (running) fields.append(element('p', 'failure', 'A running flow blocks immediate deletion.'));
      if (build.status_label === 'In Progress') fields.append(element('p', '', 'Check with the reviewer before removing this build.'));
      fields.append(element('p', '', 'Deleting this build would also remove its review history and flow results.'),
        element('div', 'detail', [count(comments, 'comment'), count(images, 'image'), count(recordings, 'recording'),
          `${count(runs, 'flow run')} (${running} running)`, count(screenshots, 'screenshot'), count(videos, 'video'),
          count(deliveries, 'queued notification')].join(' · ')),
        element('p', 'detail', siblings ? `The app and ${count(siblings, 'other build')} would stay.` : 'The app would stay.'));
      feedback('Current use is unknown. Check for open reviews, preloads, installs and downloads.', false, 'library-feedback');
    } catch (error) {
      if (!signal.aborted) feedback(error.message, true, 'library-feedback');
    }
  }

  function deleteBuild(build) {
    if (!editable || current !== build) return;
    present(`Delete build #${build.id}?`, 'Delete', async () => {
      if (!editable || current?.id !== build.id || get('builds').hidden) throw new Error('Open this build again before deleting it.');
      await api(`builds/${build.id}`, 'DELETE');
      return { removed: build.id };
    });
    fields.append(element('strong', '', `${build.name} · ${title(build)}`),
      element('p', 'detail', 'This permanently deletes the file, comments, recordings and flow reports for this build only. Other builds are kept. This won’t uninstall the app from devices.'));
    get('library-cancel').focus();
  }

  function scheduleDeletion(build) {
    if (!reviewing(build)) return;
    const cancel = !!build.delete_after;
    const confirmation = new AbortController();
    present(cancel ? 'Cancel Scheduled Deletion?' : 'Schedule Deletion?', cancel ? 'Keep Build' : 'Schedule', async () => {
      if (!reviewing(build)) throw new Error('Open this build again to change its schedule.');
      await api(`builds/${build.id}/schedule-deletion`, cancel ? 'DELETE' : 'POST', undefined, confirmation.signal);
      return { review: true };
    });
    deletionDialog = confirmation;
    fields.append(element('p', 'detail', cancel ? 'The build and its reviews will stay in the library.' : 'You can cancel before the scheduled date. Deleting a build removes its comments and recordings.'));
  }

  function buildRow(build) {
    const edited = build.version_name !== build.binary.version_name || build.build_number !== build.binary.build_number;
    const done = build.status_label === 'Done';
    const deviceOnly = build.target === 'device';
    const unavailable = build.fileUnavailable ? 'Build file unavailable.'
      : done ? 'Reopen the review to download this build.' : null;
    const target = deviceOnly ? 'Lab device only' : build.target === 'simulator' ? 'Simulator' : '';
    const platform = [target, build.minimum_os && 'iOS ' + build.minimum_os + ' or later',
      Array.isArray(build.abis) && build.abis.join(', ')].filter(Boolean);
    return {
      id: build.id, title: title(build), version: build.version_name || 'No version', status: build.status_label || 'Not reviewed',
      detail: [...platform, build.uploader, date(build.uploaded_at), bytes(build.bytes)].filter(Boolean).join(' · '),
      original: edited ? `Edited · File: ${build.binary.version_name || 'No version'} (${build.binary.build_number || 'No number'})` : null,
      deletion: build.delete_after ? `Scheduled for deletion ${date(build.delete_after)}` : null,
      open: () => navigate(build), edit: editable ? () => editBuild(build) : null,
      deviceOnly, unavailable,
      test: !unavailable && !deviceOnly && lastFleet.page !== false ? () => chooseDevice(build) : null,
      schedule: editable ? () => scheduleDeletion(build) : null,
      previewDeletion: editable && current === build ? () => previewDeletion(build) : null,
      remove: editable && current === build ? () => deleteBuild(build) : null,
    };
  }

  function buildLine(build, expanded) {
    const item = buildRow(build);
    const row = element(expanded ? 'div' : 'li');
    const text = element('div', 'device');
    const name = expanded ? element('h2', '', item.title) : button(item.title, true, item.open);
    if (!expanded) name.className = 'build-name';
    const review = element('div', 'review-state', item.status);
    review.setAttribute('data-status', build.status_label || '');
    text.append(name, element('div', 'detail', item.detail), review);
    if (item.original) text.append(element('div', 'detail', item.original));
    if (item.deletion) text.append(element('div', 'detail countdown', item.deletion));
    const actions = element('div', 'actions');
    if (item.edit) actions.append(button('Edit…', true, item.edit));
    const test = button('Test…', !!item.test, () => item.test?.());
    if (build.fileUnavailable) test.title = item.unavailable;
    else if (item.deviceOnly) test.title = 'This build requires a lab device. Browser testing uses virtual devices.';
    else if (build.status_label === 'Done') test.title = 'Reopen the review to test this build again.';
    actions.append(test);
    if (expanded) {
      const runs = element('a', '', 'Flow Runs');
      runs.href = `/?build=${build.id}#runs`;
      actions.append(runs);
      if (item.previewDeletion) actions.append(button('Preview Deletion…', true, item.previewDeletion));
      if (item.unavailable) {
        actions.append(element('span', 'detail', item.unavailable));
      } else {
        const download = element('a', '', 'Download build');
        download.download = '';
        download.href = '/api/v1/builds/' + build.id + '/file';
        actions.append(download);
      }
    }
    if (expanded && item.schedule) actions.append(button(item.deletion ? 'Keep Build…' : 'Schedule Deletion…', true, item.schedule));
    if (expanded && item.remove) actions.append(button('Delete Build…', true, item.remove));
    row.append(text, actions);
    return row;
  }

  function releases({ items, total }) {
    const pagesCount = Math.ceil(total / 100);
    const owner = member;
    const app = selected;
    async function preview(id, signal) {
      const available = () => !signal.aborted && owner === member && app === selected && location.hash === '#builds'
        && snapshot?.preview === preview && !snapshot.loading && snapshot.items?.some(item => item.id === id);
      if (!Number.isSafeInteger(id) || id <= 0 || !available()) throw new Error('This build is no longer available.');
      const result = await api(`builds/${id}/preview`, 'GET', undefined, signal);
      if (!available() || result?.build?.id !== id || result.build.app_id !== app) throw new Error('This build is no longer available.');
      const { build, comments, recordings, total } = result;
      if (typeof build.name !== 'string' || (build.bundle_id != null && typeof build.bundle_id !== 'string')
        || (build.status_label != null && !reviews.includes(build.status_label))
        || !Number.isSafeInteger(total) || total < 0 || !Number.isSafeInteger(recordings) || recordings < 0
        || !Array.isArray(comments) || comments.length !== Math.min(total, 3)
        || comments.some(note => !Number.isSafeInteger(note?.id) || note.id <= 0 || typeof note.body !== 'string'
          || typeof note.author !== 'string' || !Number.isSafeInteger(note.createdAt) || note.createdAt <= 0
          || typeof note.image !== 'boolean' || typeof note.truncated !== 'boolean')) throw new Error('Unable to read this review.');
      const { title, status, detail, deletion, original } = buildRow(build);
      return { title, status, detail, deletion, original, name: build.name, bundle: build.bundle_id, recordings, total,
        comments: comments.map(note => ({ ...note, posted: date(note.createdAt) })) };
    }
    snapshot = { ...snapshot, loading: false, items: items.map(buildRow), itemsFor: app, page: page + 1, pages: pagesCount, preview,
      empty: search.value || filter.value ? 'No builds match these filters.' : 'No builds yet.',
      previous: page > 0 ? () => { page--; loadResults(); } : null,
      next: page + 1 < pagesCount ? () => { page++; loadResults(); } : null };
    if (dashboard) return publishDashboard();
    const list = get('build-list');
    const pages = get('build-pages');
    pages.replaceChildren();
    list.replaceChildren();
    const groups = new Map();
    for (const build of items) {
      const version = build.version_name || 'No version';
      if (!groups.has(version)) {
        const section = element('section');
        const details = element('details');
        details.open = groups.size === 0;
        const rows = element('ul');
        details.append(element('summary', '', version), rows);
        section.append(details);
        list.append(section);
        groups.set(version, rows);
      }
      groups.get(version).append(buildLine(build, false));
    }
    if (!items.length) list.append(element('p', 'detail', snapshot.empty));
    if (page || total > 100) pages.append(button('Previous', !!snapshot.previous, () => snapshot.previous?.()),
      element('span', 'detail', `Page ${page + 1} of ${pagesCount}`), button('Next', !!snapshot.next, () => snapshot.next?.()));
  }

  function selectApp(id) {
    if (!apps.some(app => app.id === id)) return;
    if (id === selected && snapshot?.items && !snapshot.loading && !page && !search.value && !filter.value) return;
    selected = id;
    if (new URLSearchParams(location.search).has('app')) history.replaceState(null, '', `/?app=${id}#builds`);
    search.value = filter.value = '';
    page = 0;
    load({ switching: true });
  }

  function drawApps(keepResults = false) {
    const list = get('app-list');
    list.replaceChildren();
    if (!apps.some(app => app.id === selected)) selected = apps[0]?.id ?? null;
    const keep = keepResults && selected != null && selected === snapshot?.itemsFor;
    snapshot = { apps: apps.map(({ id, name }) => ({ id, name })), selected, selectApp, upload: editable ? upload : null,
      ...(keep ? { items: snapshot.items, itemsFor: selected, loading: true } : { items: null }) };
    get('app-title').textContent = apps.find(app => app.id === selected)?.name ?? '';
    if (!dashboard) for (const app of apps) {
      const control = button(app.name, true, () => selectApp(app.id));
      control.setAttribute('aria-pressed', String(selected === app.id));
      list.append(control);
    }
    get('catalog').hidden = !apps.length;
    get('manage-app').hidden = !editable;
    if (!apps.length) feedback(dashboard ? '' : editable ? 'Upload a build to add its app automatically, or add an app first.' : 'No apps have been shared yet.');
    publishDashboard();
  }

  function recordings(items) {
    const list = element('ul');
    for (const recording of items) {
      const row = element('li');
      const posted = date(recording.createdAt);
      const text = element('div', '', [recording.author, posted].filter(Boolean).join(' · '));
      text.append(element('div', 'detail', `${bytes(recording.fileSize)} · Expires ${date(recording.expiresAt)}`));
      const link = element('a', '', 'Download');
      if (!recording.author) link.setAttribute('aria-label', `Download recording from ${posted}`);
      link.href = recording.url;
      row.append(text, link);
      list.append(row);
    }
    get('recording-list').replaceChildren(items.length ? list : element('p', 'detail', 'No recordings. Shared recordings are available for 72 hours.'));
  }

  function comments(build, items) {
    const list = get('comment-list');
    list.replaceChildren();
    if (!items.length) list.append(element('p', 'detail', 'No comments on this build yet.'));
    let previous = '';
    const today = new Date();
    const yesterday = new Date();
    yesterday.setDate(today.getDate() - 1);
    for (const comment of items) {
      const posted = new Date(comment.created_at * 1000);
      const day = posted.toDateString();
      if (day !== previous) {
        const label = day === today.toDateString() ? 'Today' : day === yesterday.toDateString() ? 'Yesterday' : posted.toLocaleDateString();
        list.append(element('h3', 'heading', label));
        previous = day;
      }
      const item = element('article');
      item.id = `comment-${comment.id}`;
      const top = element('div', 'toolbar');
      const time = posted.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
      const copy = button('Copy Link', true, async () => {
        try {
          await navigator.clipboard.writeText(`${location.origin}/?build=${build.id}#${item.id}`);
          copy.textContent = 'Copied';
        } catch { copy.textContent = 'Couldn’t copy link'; }
      });
      top.append(element('h3', '', `${comment.author} · ${time}`), copy);
      if (comment.can_delete === true && Number.isSafeInteger(comment.id) && comment.id > 0) {
        const remove = button('Delete…', true, () => {
          present('Delete this comment?', 'Delete', async () => {
            if (current !== build) throw new Error('Open this review again.');
            await api('comments/' + comment.id, 'DELETE');
            return { review: true };
          });
          fields.append(element('p', '', comment.author + ' · ' + comment.body.slice(0, 180)),
            element('p', 'detail', 'This also removes any attached image. This cannot be undone.'));
        });
        remove.setAttribute('aria-label', 'Delete comment by ' + comment.author);
        top.append(remove);
      }
      item.append(top, element('p', '', comment.body));
      for (const attachment of comment.attachments) {
        const link = element('a');
        link.href = attachment.file_path;
        link.target = '_blank';
        link.rel = 'noopener';
        const image = element('img');
        image.alt = `Image from ${comment.author}`;
        image.loading = 'lazy';
        image.src = attachment.file_path;
        link.append(image);
        item.append(link);
      }
      list.append(item);
      if (`#${item.id}` === location.hash) item.scrollIntoView({ block: 'center' });
    }
  }

  commentForm.onsubmit = async event => {
    event.preventDefault();
    const build = current;
    const form = new FormData(commentForm);
    const image = form.get('attachment');
    if (!image.name) form.delete('attachment');
    else if (image.size > 5 * 1024 * 1024 || !['image/png', 'image/jpeg', 'image/webp'].includes(image.type)) {
      feedback('Choose a PNG, JPEG or WebP image up to 5 MB.', true, 'comment-message');
      return;
    }
    const post = commentForm.querySelector('button');
    post.disabled = true;
    form.set('build_id', build.id);
    feedback('Posting…', false, 'comment-message');
    try {
      await api('comments', 'POST', form);
      if (current !== build) return;
      commentForm.reset();
      feedback('Comment posted.', false, 'comment-message');
      const items = await api(`comments?build_id=${build.id}`);
      if (current === build) comments(build, items);
    } catch (error) {
      if (current === build) feedback(error.message, true, 'comment-message');
    } finally { post.disabled = false; }
  };

  function navigate(build) {
    history.pushState(null, '', build ? address(build) : '/#builds');
    return load();
  }

  function loadResults() {
    return load({ resultsOnly: true });
  }

  async function load({ switching = false, resultsOnly = false } = {}) {
    if (deletionDialog) closeDialog();
    clearTimeout(debounce);
    testing = null;
    const serial = ++generation;
    const query = new URLSearchParams(location.search);
    const buildId = query.get('build');
    const app = query.get('app');
    const detail = /^[1-9]\d*$/.test(buildId) && Number.isSafeInteger(Number(buildId));
    // Keep the last results on screen until the next set is ready. Only an
    // app switch needs to lock the title, Manage App and filter controls too.
    const swap = (switching || resultsOnly) && !!dashboard && !detail && !!snapshot?.apps && selected != null;
    // The selected app changes immediately, but its rows arrive later. Only reuse
    // the last complete list when returning to the app those rows belong to.
    const refreshing = !swap && !!dashboard && !detail && !!snapshot?.items && selected === snapshot.itemsFor
      && (!app || app === String(selected));
    get('releases').inert = (swap && switching) || (!swap && !detail && !!snapshot?.items && !refreshing);
    if (detail || snapshot?.review) snapshot = null;
    else if (snapshot) snapshot = { ...snapshot, selected, loading: true, items: swap || refreshing ? snapshot.items : null };
    publishDashboard();
    if (String(current?.id) !== buildId) {
      commentForm.reset();
      feedback('', false, 'comment-message');
      current = null;
    }
    get('catalog').hidden = detail;
    get('review').hidden = true;
    get('library-title').textContent = detail ? 'Review' : 'Builds';
    get('add-app').hidden = get('upload-build').hidden = detail || !editable;
    feedback('Loading…');
    if (swap || refreshing) get('library-message').className = 'sr-only';
    try {
      if (detail) {
        const [build, notes, movies] = await Promise.all([api(`builds/${buildId}`),
          dashboardFeatures.buildReview ? null : api(`comments?build_id=${buildId}`),
          dashboardFeatures.buildReview ? null : api(`recordings?buildId=${buildId}`)]);
        if (serial !== generation) return;
        if (build?.id !== Number(buildId)) throw new Error('The fleet did not return the requested build.');
        current = build;
        selected = build.app_id;
        get('library-title').textContent = build.name;
        get('review').hidden = false;
        const linked = /^#comment-([1-9]\d*)$/.exec(location.hash);
        snapshot = { review: buildRow(build), back: () => navigate(null), panel: dashboardFeatures.buildReview,
          linkedComment: linked && Number.isSafeInteger(Number(linked[1])) ? Number(linked[1]) : null };
        if (dashboard) publishDashboard();
        else get('build-summary').replaceChildren(button('All Builds', true, snapshot.back), buildLine(build, true));
        if (!dashboardFeatures.buildReview) {
          recordings(movies);
          comments(build, notes);
        }
        feedback('');
      } else {
        if (!swap) {
          const result = await api('apps');
          if (serial !== generation) return;
          apps = result;
          if (app && apps.some(item => String(item.id) === app)) selected = Number(app);
          drawApps(refreshing);
          if (!selected) return;
        }
        const params = new URLSearchParams({ app_id: selected, limit: 100, page, q: search.value, status: filter.value });
        get('build-list').replaceChildren();
        get('build-pages').replaceChildren();
        const builds = await api(`builds?${params}`);
        if (serial === generation) {
          if (swap && switching) get('app-title').textContent = apps.find(app => app.id === selected).name;
          feedback('');
          releases(builds);
          return true;
        }
      }
    } catch (error) {
      if (serial !== generation) return;
      if (swap || refreshing) drawApps();
      else if (snapshot && !snapshot.review) {
        snapshot = { ...snapshot, loading: false };
        publishDashboard();
      }
      feedback(error.message, true);
      if (detail) get('library-message').append(' ', button('All Builds', true, () => navigate(null)));
    } finally {
      if (serial === generation) get('releases').inert = false;
    }
  }

  get('reload-library').onclick = load;
  search.oninput = () => { generation++; page = 0; clearTimeout(debounce); debounce = setTimeout(loadResults, 200); };
  filter.onchange = () => { page = 0; loadResults(); };

  function show(visible, fleet) {
    generation++;
    testing = null;
    clearTimeout(debounce);
    const limit = value => Number.isSafeInteger(value) && value > 0 ? value : 0;
    maxBuildBytes = limit(fleet?.max_build_bytes);
    maxUnpackedBytes = limit(fleet?.max_unpacked_build_bytes);
    if (transfer || !visible || member !== fleet?.member_id || role !== fleet?.role || !fleet) {
      submit = null;
      transfer?.abort();
      resetControls();
      if (dialog.open) closeDialog();
    }
    if (member !== fleet?.member_id || role !== fleet?.role || !fleet) {
      member = fleet?.member_id;
      role = fleet?.role;
      editable = ['admin', 'developer', 'qa'].includes(role);
      get('manage-app').hidden = get('add-app').hidden = get('upload-build').hidden = !editable;
      selected = current = null;
      snapshot = null;
      apps = [];
      page = 0;
      search.value = filter.value = '';
      commentForm.reset();
      for (const id of ['app-list', 'build-list', 'build-summary', 'comment-list', 'recording-list', 'library-fields', 'app-title', 'library-message', 'comment-message', 'library-title', 'build-pages']) get(id).replaceChildren();
    }
    if (visible) load();
  }
  function connectReview() {
    // The basic page can finish loading a comment link before the dashboard starts.
    // Leave it in place if someone is already editing or confirming a change.
    if (!snapshot?.review || snapshot.panel || dialog.open || get('review').contains(document.activeElement)) return;
    const { body, attachment } = commentForm.elements;
    if (body.value || attachment.files.length || commentForm.querySelector('button').disabled) return;
    for (const id of ['build-summary', 'recording-list', 'comment-list']) get(id).replaceChildren();
    snapshot = { ...snapshot, panel: true };
  }

  return { show, api, snapshot: () => snapshot, picker, connectReview };
})();

if (joined) showSections();

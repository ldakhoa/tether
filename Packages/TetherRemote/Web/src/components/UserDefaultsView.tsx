// An app's User Defaults inside the Apps tab, in place of the list: what the Mac's sheet shows,
// without its editing. A row opens to the whole value.

import { ChevronRight } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import {
  domainTitle,
  filterPreferences,
  parsePreferences,
  preferenceSummary,
  preferenceText,
  typeTitle,
} from '../lib/userDefaults.ts';
import type { Preference, Preferences } from '../lib/userDefaults.ts';
import { errorMessage } from '../types.ts';
import type { CallTool } from '../types.ts';
import { MacFilterField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacContextMenu, MacMenuItem } from '../ui/MacMenu.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

export function UserDefaultsView({ appName, bundleId, callTool, onDone }: {
  appName: string;
  bundleId: string;
  callTool: CallTool;
  onDone: () => void;
}) {
  const [preferences, setPreferences] = useState<Preferences | null>(null);
  const [domainName, setDomainName] = useState('');
  const [filter, setFilter] = useState('');
  const [expanded, setExpanded] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    let current = true;
    setLoading(true);
    setError('');
    setNotice('');
    async function load() {
      try {
        const read = parsePreferences(await callTool('get_user_defaults', { bundle_id: bundleId, format: 'json' }));
        if (current) setPreferences(read);
      } catch (failure) {
        if (failure instanceof Error && failure.name === 'StaleReply') return;
        if (current) setError(errorMessage(failure));
      }
      if (current) setLoading(false);
    }
    load();
    return () => { current = false; };
  }, [callTool, bundleId, revision]);

  const domains = preferences?.domains ?? [];
  const domain = domains.find((candidate) => candidate.name === domainName) ?? domains[0];
  const entries = useMemo(() => filterPreferences(domain?.entries ?? [], filter), [domain, filter]);

  function copy(text: string, what: string) {
    if (!navigator.clipboard) {
      setNotice(`This browser cannot copy the ${what}.`);
      return;
    }
    navigator.clipboard.writeText(text)
      .then(() => setNotice(`Copied the ${what}.`))
      .catch(() => setNotice(`This browser did not let the page copy the ${what}.`));
  }

  let status = notice;
  if (loading) status = 'Reading preferences…';
  else if (!status && preferences) {
    status = `${entries.length} of ${domain?.entries.length ?? 0} keys`;
    if (preferences.leftOut) status += ` · ${preferences.leftOut} more are too many to show`;
  }

  return (
    <div className="flex flex-1 flex-col gap-2 min-h-0" id="user-defaults">
      <header className="flex flex-none items-start gap-2">
        <div className="flex-1 min-w-0">
          <h3 className="text-[12.5px] font-semibold text-primary leading-snug">User Defaults</h3>
          <p className="text-[11px] text-secondary truncate" title={bundleId}>{appName} · {bundleId}</p>
        </div>
        <button type="button" className="push-button small flex-none" onClick={onDone}>Done</button>
      </header>

      {domains.length > 1 && (
        <MacSegmentedControl
          value={domain?.name ?? ''}
          options={domains.map((item) => ({ value: item.name, label: domainTitle(item) }))}
          ariaLabel="Domain"
          onChange={setDomainName}
        />
      )}

      <div className="flex flex-none">
        <MacFilterField
          value={filter}
          placeholder="Filter by key, type or value"
          ariaLabel="Filter by key, type or value"
          onChange={setFilter}
        />
      </div>

      {error && <p className="px-1 text-[11.5px] text-error" role="alert">{error}</p>}

      {!error && !loading && entries.length === 0 && (
        <div className="px-3 py-6 text-center">
          <p className="text-[12.5px] font-semibold text-secondary">{filter.trim() ? 'No Results' : 'Nothing Saved'}</p>
          <p className="mt-1 text-[11.5px] text-tertiary break-words">
            {filter.trim()
              ? `No key, type or value matches “${filter.trim()}”.`
              : `${appName} has not saved a preference in this domain.`}
          </p>
        </div>
      )}

      {entries.length > 0 && (
        <div className="mac-card flex flex-[0_1_auto] flex-col min-h-0 overflow-hidden">
          <ul className="flex-1 min-h-0 m-0 p-1 overflow-y-auto thin-scroll list-none divide-y divide-separator" aria-label="Preferences">
            {entries.map((entry) => (
              <PreferenceRow
                key={entry.key}
                entry={entry}
                open={expanded === entry.key}
                onToggle={() => setExpanded(expanded === entry.key ? null : entry.key)}
                onCopy={copy}
              />
            ))}
          </ul>
        </div>
      )}

      <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
        <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
          {error ? '' : status}
        </span>
        <MacTooltip label="Read the preferences again" side="top">
          <button
            type="button"
            className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
            aria-label="Refresh"
            disabled={loading}
            onClick={() => setRevision((value) => value + 1)}
          >
            <Icon name="refresh" className={`icon w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
          </button>
        </MacTooltip>
      </footer>
    </div>
  );
}

function PreferenceRow({ entry, open, onToggle, onCopy }: {
  entry: Preference;
  open: boolean;
  onToggle: () => void;
  onCopy: (text: string, what: string) => void;
}) {
  const text = preferenceText(entry);
  return (
    <MacContextMenu
      trigger={(
        <li data-key={entry.key}>
          <button
            type="button"
            className="flex items-center gap-1.5 w-full min-h-[42px] px-1.5 py-1.5 rounded-[8px] border-0 bg-transparent text-left hover:bg-hover transition-colors"
            aria-expanded={open}
            onClick={onToggle}
          >
            <ChevronRight
              className={`w-3 h-3 flex-none text-tertiary transition-transform ${open ? 'rotate-90' : ''}`}
              strokeWidth={2}
              aria-hidden
            />
            <span className="flex flex-col flex-[1_1_55%] min-w-0">
              <span className="font-mono text-[11.5px] text-primary truncate" title={entry.key}>{entry.key}</span>
              <span className="text-[10.5px] text-secondary">{typeTitle(entry.type)}</span>
            </span>
            <span className="flex-[0_1_45%] min-w-0 font-mono text-[11px] text-secondary text-right truncate">
              {preferenceSummary(entry)}
            </span>
          </button>
          {open && (
            <pre className="m-0 mx-1.5 mb-1.5 max-h-40 overflow-auto thin-scroll rounded-[6px] bg-control p-2 font-mono text-[10.5px] leading-relaxed text-primary whitespace-pre-wrap break-all select-text">
              {text ?? 'This value is too long to show here. It begins:\n' + preferenceSummary(entry)}
            </pre>
          )}
        </li>
      )}
    >
      <MacMenuItem label="Copy Key" onClick={() => onCopy(entry.key, 'key')} />
      <MacMenuItem label="Copy Value" disabled={text === null} onClick={() => onCopy(text ?? '', 'value')} />
    </MacContextMenu>
  );
}

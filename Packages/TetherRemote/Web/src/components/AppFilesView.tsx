// An app's data container inside the Apps tab, in place of the list: folders to browse and files to
// look at or download. Nothing on the device is changed.

import { ArrowLeft, ChevronRight, Download, File, Folder, Link2 } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import {
  childPath,
  fileSize,
  LIST_LIMIT,
  parentPath,
  parseAppFile,
  parseFolder,
  previewText,
} from '../lib/appFiles.ts';
import type { AppFile, AppFileContent, AppFolder } from '../lib/appFiles.ts';
import { errorMessage } from '../types.ts';
import type { CallTool } from '../types.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

function detailsOf(file: AppFile): string {
  const parts = file.kind === 'folder' ? [] : [file.kind === 'link' ? 'Link' : fileSize(file.size)];
  if (file.modified !== null) parts.push(dateFormat.format(new Date(file.modified * 1000)));
  return parts.join(' · ');
}

/** Saves the bytes under `name` in the browser's downloads, never opening them as a page. */
function download(name: string, data: Uint8Array) {
  const url = URL.createObjectURL(new Blob([data as Uint8Array<ArrayBuffer>], { type: 'application/octet-stream' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
}

export function AppFilesView({ appName, bundleId, callTool, onDone }: {
  appName: string;
  bundleId: string;
  callTool: CallTool;
  onDone: () => void;
}) {
  const [path, setPath] = useState('');
  const [folder, setFolder] = useState<AppFolder | null>(null);
  const [selected, setSelected] = useState<AppFile | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    let current = true;
    setFolder(null);
    setLoading(true);
    setError('');
    async function load() {
      try {
        const read = parseFolder(await callTool('list_app_files', {
          bundle_id: bundleId, path, limit: LIST_LIMIT, format: 'json',
        }));
        if (current) setFolder(read);
      } catch (failure) {
        if (failure instanceof Error && failure.name === 'StaleReply') return;
        if (current) setError(errorMessage(failure));
      }
      if (current) setLoading(false);
    }
    load();
    return () => { current = false; };
  }, [callTool, bundleId, path, revision]);

  let status = '';
  if (loading) status = 'Reading files…';
  else if (folder && folder.total > folder.entries.length) status = `Showing ${folder.entries.length} of ${folder.total} items`;
  else if (folder) status = `${folder.total} ${folder.total === 1 ? 'item' : 'items'}`;

  return (
    <div className="flex flex-1 flex-col gap-2 min-h-0" id="app-files">
      <header className="flex flex-none items-start gap-2">
        <div className="flex-1 min-w-0">
          <h3 className="text-[12.5px] font-semibold text-primary leading-snug">App Data Container</h3>
          <p className="text-[11px] text-secondary truncate" title={bundleId}>{appName} · {bundleId}</p>
        </div>
        <button type="button" className="push-button small flex-none" onClick={onDone}>Done</button>
      </header>

      {(path || selected) && (
        <div className="flex flex-none items-center gap-1.5 min-w-0">
          <button
            type="button"
            className="push-button small w-[26px] px-0 flex-none"
            aria-label="Back"
            onClick={() => (selected ? setSelected(null) : setPath(parentPath(path)))}
          >
            <ArrowLeft className="w-3.5 h-3.5" strokeWidth={2} aria-hidden />
          </button>
          <span className="font-mono text-[11px] text-secondary break-all select-text">
            {selected ? childPath(path, selected.name) : path}
          </span>
        </div>
      )}

      {selected ? (
        <FileView
          key={childPath(path, selected.name)}
          file={selected}
          path={childPath(path, selected.name)}
          bundleId={bundleId}
          callTool={callTool}
        />
      ) : (
        <>
          {error && <p className="px-1 text-[11.5px] text-error" role="alert">{error}</p>}
          {folder && folder.entries.length === 0 && (
            <p className="px-3 py-6 text-center text-[11.5px] text-secondary">This folder is empty.</p>
          )}
          {folder && folder.entries.length > 0 && (
            <div className="mac-card flex flex-[0_1_auto] flex-col min-h-0 overflow-hidden">
              <ul className="flex-1 min-h-0 m-0 p-1 overflow-y-auto thin-scroll list-none divide-y divide-separator" aria-label="Files">
                {folder.entries.map((file) => {
                  const Kind = file.kind === 'folder' ? Folder : file.kind === 'link' ? Link2 : File;
                  return (
                    <li key={file.name} data-name={file.name}>
                      <button
                        type="button"
                        className="flex items-center gap-2 w-full min-h-[40px] px-2 py-1 rounded-[8px] border-0 bg-transparent text-left hover:bg-hover disabled:opacity-50 transition-colors"
                        disabled={file.kind !== 'folder' && file.kind !== 'file'}
                        onClick={() => (file.kind === 'folder' ? setPath(childPath(path, file.name)) : setSelected(file))}
                      >
                        <Kind
                          className={`w-4 h-4 flex-none ${file.kind === 'folder' ? 'text-accent' : 'text-secondary'}`}
                          strokeWidth={1.7}
                          aria-hidden
                        />
                        <span className="flex flex-1 flex-col min-w-0">
                          <span className="text-[12px] text-primary truncate" title={file.name}>{file.name}</span>
                          <span className="text-[10.5px] text-secondary truncate">{detailsOf(file)}</span>
                        </span>
                        {file.kind === 'folder' && (
                          <ChevronRight className="w-3 h-3 flex-none text-tertiary" strokeWidth={2} aria-hidden />
                        )}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
          <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
            <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
              {error ? '' : status}
            </span>
            <MacTooltip label="Read the folder again" side="top">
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
        </>
      )}
    </div>
  );
}

function FileView({ file, path, bundleId, callTool }: {
  file: AppFile;
  path: string;
  bundleId: string;
  callTool: CallTool;
}) {
  const [content, setContent] = useState<AppFileContent | null>(null);
  const [error, setError] = useState('');
  const [picture, setPicture] = useState('');
  const preview = useMemo(() => (content?.kind === 'text' ? previewText(content.data) : null), [content]);

  useEffect(() => {
    let current = true;
    async function load() {
      try {
        const read = parseAppFile(await callTool('read_app_file', { bundle_id: bundleId, path }));
        if (current) setContent(read);
      } catch (failure) {
        if (failure instanceof Error && failure.name === 'StaleReply') return;
        if (current) setError(errorMessage(failure));
      }
    }
    load();
    return () => { current = false; };
  }, [callTool, bundleId, path]);

  useEffect(() => {
    if (content?.kind !== 'image') return undefined;
    const url = URL.createObjectURL(new Blob([content.data as Uint8Array<ArrayBuffer>], { type: content.mimeType }));
    setPicture(url);
    return () => URL.revokeObjectURL(url);
  }, [content]);

  return (
    <>
      <div className="flex flex-none items-center gap-2">
        <span className="flex-1 min-w-0 text-[11px] text-secondary">{detailsOf(file)}</span>
        <button
          type="button"
          className="push-button small flex-none gap-1.5"
          disabled={!content}
          onClick={() => content && download(file.name, content.data)}
        >
          <Download className="w-3 h-3" strokeWidth={2} aria-hidden />
          Download
        </button>
      </div>
      <div className="mac-card flex-1 min-h-0 mb-2 p-2.5 overflow-auto thin-scroll select-text" tabIndex={0}>
        {error && <p className="text-[11.5px] text-error" role="alert">{error}</p>}
        {!error && !content && <p className="text-[11.5px] text-secondary" role="status">Reading file…</p>}
        {preview && (
          <pre className="m-0 font-mono text-[10.5px] leading-relaxed text-primary whitespace-pre-wrap break-all">
            {preview.text}
          </pre>
        )}
        {preview?.cut && (
          <p className="mt-2 text-[11px] text-tertiary">Only the start is shown. Download the file to see all of it.</p>
        )}
        {content?.kind === 'image' && picture && (
          <img src={picture} alt={file.name} className="block max-w-full mx-auto" />
        )}
        {content?.kind === 'binary' && (
          <p className="py-6 text-center text-[11.5px] text-secondary">No preview. Download the file to open it.</p>
        )}
        {content?.kind === 'empty' && (
          <p className="py-6 text-center text-[11.5px] text-secondary">This file is empty.</p>
        )}
      </div>
    </>
  );
}

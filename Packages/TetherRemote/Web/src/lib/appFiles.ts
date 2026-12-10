// An app's data container as `list_app_files` (with `format: "json"`) and `read_app_file` answer a
// browser. Read only: the browser writes and deletes nothing.

import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export interface AppFile {
  name: string;
  /** file, folder, link or other. A link is never followed. */
  kind: string;
  size: number;
  /** Seconds since 1970, when the device says. */
  modified: number | null;
}

export interface AppFolder {
  /** Relative to the container; empty is the container itself. */
  path: string;
  /** How many entries the folder holds, which may be more than are listed. */
  total: number;
  entries: AppFile[];
}

export interface AppFileContent {
  /** text, image (a PNG or JPEG), binary or empty. */
  kind: 'text' | 'image' | 'binary' | 'empty';
  size: number;
  data: Uint8Array;
  mimeType: string;
}

/** The most entries one listing asks for: all the tool gives. */
export const LIST_LIMIT = 1000;
/** How much of a text file is put on the page; the download has all of it. */
export const MAX_PREVIEW_CHARACTERS = 200_000;

export function parseFolder(result: RemoteResult): AppFolder {
  const data = parseJSON<{ path?: unknown; total?: unknown; entries?: unknown }>(result, 'file list');
  if (typeof data?.path !== 'string' || !Array.isArray(data.entries)) {
    throw new Error('Tether sent a file list the page cannot read.');
  }
  const entries: AppFile[] = [];
  for (const raw of data.entries) {
    if (typeof raw?.name !== 'string' || !raw.name) continue;
    entries.push({
      name: raw.name,
      kind: String(raw.kind ?? 'other'),
      size: typeof raw.size === 'number' ? raw.size : 0,
      modified: typeof raw.modified === 'number' ? raw.modified : null,
    });
  }
  return { path: data.path, total: typeof data.total === 'number' ? data.total : entries.length, entries };
}

export function parseAppFile(result: RemoteResult): AppFileContent {
  const said = parseJSON<{ kind?: unknown; size?: unknown }>(result, 'file');
  const kind = said?.kind;
  if (kind !== 'text' && kind !== 'image' && kind !== 'binary' && kind !== 'empty') {
    throw new Error('Tether sent a file the page cannot read.');
  }
  const attached = result.type === 'tool' ? result.images?.[0] : undefined;
  if (kind !== 'empty' && !attached) throw new Error('Tether sent no content for the file.');
  return {
    kind,
    size: typeof said.size === 'number' ? said.size : attached?.data.length ?? 0,
    data: attached?.data ?? new Uint8Array(),
    mimeType: attached?.mimeType ?? 'application/octet-stream',
  };
}

export function childPath(folder: string, name: string): string {
  return folder ? `${folder}/${name}` : name;
}

export function parentPath(path: string): string {
  return path.slice(0, Math.max(path.lastIndexOf('/'), 0));
}

export function fileSize(bytes: number): string {
  if (bytes === 1) return '1 byte';
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

export function previewText(data: Uint8Array): { text: string; cut: boolean } {
  const text = new TextDecoder().decode(data);
  return text.length > MAX_PREVIEW_CHARACTERS
    ? { text: text.slice(0, MAX_PREVIEW_CHARACTERS), cut: true }
    : { text, cut: false };
}

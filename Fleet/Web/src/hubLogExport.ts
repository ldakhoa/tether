import { levels } from './hubCondition.ts';

export interface LogLine { at: number; level: string; text: string }
export interface LogExport { earlier: number; keptHere: number; lines: LogLine[] }

// The hub keeps at most 1000 entries, each at most 400 characters.
export const maxLogBytes = 2 * 1024 * 1024;

export function parseLogExport(text: string): LogExport | null {
  let data;
  try { data = JSON.parse(text); } catch { return null; }
  if (!Array.isArray(data?.lines) || data.lines.length > 1000) return null;
  const { earlier, keptHere } = data;
  if (![earlier, keptHere].every(n => Number.isSafeInteger(n) && n >= 0)
    || earlier + keptHere + data.lines.length > 1000) return null;
  const lines: LogLine[] = [];
  for (const line of data.lines) {
    if (!Number.isSafeInteger(line?.at) || line.at < 0 || line.at > 8640000000000
      || !levels.includes(line.level) || typeof line.text !== 'string'
      || line.text.length > 800 || [...line.text].length > 400 || /\p{Cc}/u.test(line.text)) return null;
    lines.push({ at: line.at, level: line.level, text: line.text });
  }
  return { earlier, keptHere, lines };
}

export function matchingLines(lines: LogLine[], level: string, search: string) {
  const term = search.trim().toLowerCase();
  return lines.filter(line => (!level || line.level === level) && line.text.toLowerCase().includes(term));
}

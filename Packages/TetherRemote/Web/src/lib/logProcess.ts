import type { FleetBuild } from './fleetBuild.ts';
import type { LogEntry } from './tools.ts';

export function validProcess(name: string): boolean {
  return name.length > 0 && name.length <= 255 && name.trim() === name && !/[\u0000-\u001f\u007f/\\]/.test(name);
}

export function buildProcess(build: FleetBuild | null): string | null {
  if (!build) return null;
  const name = build.process_name ?? (build.platform === 'android' ? build.bundle_id : null);
  return name && validProcess(name) ? name : null;
}

export function processOptions(build: string | null, selected: string | null, lines: LogEntry[]) {
  const names = new Set<string>();
  if (selected) names.add(selected);
  for (const line of lines) {
    if (line.process && validProcess(line.process)) names.add(line.process);
  }
  const options = [{ value: 'all', label: 'All Processes' }];
  if (build) {
    names.delete(build);
    options.push({ value: `name:${build}`, label: `Build: ${build}` });
  }
  for (const name of Array.from(names).sort()) options.push({ value: `name:${name}`, label: name });
  options.push({ value: 'other', label: 'Other Process…' });
  return options;
}

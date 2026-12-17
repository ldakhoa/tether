import { matchTargets, viewport } from './flowCapture.ts';
import type { CaptureScreen } from './flowCapture.ts';
import { effectSample, safeIdentifier, sensitiveIdentifier } from './flowEffects.ts';
import type { ElementTree } from '../types.ts';

function distance(left: string, right: string) {
  const costs = Array.from({ length: right.length + 1 }, (_, index) => index);
  for (let row = 1; row <= left.length; row++) {
    let diagonal = costs[0];
    costs[0] = row;
    for (let column = 1; column <= right.length; column++) {
      const replace = diagonal + Number(left[row - 1] !== right[column - 1]);
      diagonal = costs[column];
      costs[column] = Math.min(replace, 1 + Math.min(diagonal, costs[column - 1]));
    }
  }
  return costs[right.length];
}

function key(identifier: string) {
  return identifier.toLowerCase().replace(/[^a-z0-9]/g, '');
}

export function repairIds(original: string, tree: ElementTree, screen: CaptureScreen): string[] {
  const [width, height] = viewport(screen);
  if (!safeIdentifier(original) || sensitiveIdentifier(original) || tree.screen.width !== width || tree.screen.height !== height) return [];
  const wanted = key(original);
  const sample = effectSample(tree);
  if (wanted.length < 3 || !sample || sample.hasInput || sample.candidates.has(`id:${original}`)) return [];
  const matches: { id: string; edits: number }[] = [];
  for (const { id } of matchTargets(tree, screen)) {
    if (!id || !sample.candidates.get(`id:${id}`) || /[a-z0-9]{32}/i.test(id)) continue;
    const candidate = key(id);
    const edits = distance(wanted, candidate);
    if (edits <= Math.floor(Math.max(wanted.length, candidate.length) / 3) || candidate.includes(wanted)) matches.push({ id, edits });
  }
  return matches.sort((first, second) => first.edits - second.edits || (first.id < second.id ? -1 : 1))
    .slice(0, 3).map(match => match.id);
}

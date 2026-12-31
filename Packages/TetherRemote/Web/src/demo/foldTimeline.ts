import type { ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';

interface Foldable {
  name: string;
  foldable: boolean;
  fold(degrees: number): Promise<void>;
}

/** Validate the entire sequence before moving the hinge, then use the same animation as the toolbar. */
export function foldTimeline(device: Foldable, args: Record<string, unknown>): ToolOutput | Promise<ToolOutput> {
  if (!device.foldable) return refused(`${device.name} cannot fold.`);
  const frames = args.keyframes;
  if (!Array.isArray(frames) || frames.length < 2 || frames.length > 32) return refused('Choose 2 to 32 hinge angles.');
  let previous = -1;
  for (const frame of frames) {
    if (!Number.isInteger(frame?.at_ms) || frame.at_ms > 60_000 || (previous < 0 ? frame.at_ms !== 0 : frame.at_ms <= previous)
      || !Number.isFinite(frame.angle) || frame.angle < 0 || frame.angle > 180) {
      return refused('Start at zero and increase each time up to 60 seconds, with angles from 0° to 180°.');
    }
    previous = frame.at_ms;
  }
  return playFold(device, frames);
}

async function playFold(device: Foldable, frames: { angle: number; at_ms: number }[]): Promise<ToolOutput> {
  const start = performance.now();
  for (const frame of frames) {
    const delay = start + frame.at_ms - performance.now();
    if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
    await device.fold(frame.angle);
  }
  return said(`Set ${frames.length} hinge angles. The last target was ${frames.at(-1)!.angle}°.`);
}

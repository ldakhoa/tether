import type { Device } from '../types.ts';
import { inDisplayOrder } from './devices.ts';

const PAGE_SIZE = 4;

export const GRID_PREVIEW = { maxLongSide: 576, maxFps: 20 };

export function gridPage(devices: readonly Device[], requestedPage: number) {
  // By name, so a tile does not change page when the host's recent order moves.
  const booted = devices.filter((device) => device.state === 'booted').sort(inDisplayOrder);
  const pageCount = Math.max(1, Math.ceil(booted.length / PAGE_SIZE));
  const page = Math.min(pageCount - 1, Math.max(0, requestedPage));
  const first = page * PAGE_SIZE;
  return { page, pageCount, devices: booted.slice(first, first + PAGE_SIZE) };
}

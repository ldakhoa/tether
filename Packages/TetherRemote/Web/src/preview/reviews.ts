// Live uses the same saved-review protocol as the browser demo. The frozen
// screenshot is owned by that draft, even if the app changes before Save.
import { getDemoReview, listDemoReviews, reviewCheckpoint, saveDemoReview, type ReviewDevice } from '../demo/reviews.ts';
import type { ToolOutput } from '../demo/network.ts';
import { shapeBounds, type SavedReviewRecord } from '../lib/review.ts';
import type { PreviewDevice } from './device.ts';
import { refs } from './elements.ts';
import { frozen, source } from './live.ts';

type Pictures = Record<string, string>;
const pictures = new WeakMap<PreviewDevice, Map<string, Pictures>>();
const writing = new WeakSet<PreviewDevice>();

function detail(result: ToolOutput, images: Pictures, includeImages: boolean) {
  if (result.isError) return result;
  const record: SavedReviewRecord = JSON.parse(result.text);
  for (const note of record.notes) {
    const file = 'note-' + note.number + '.png';
    if (images[file]) note.cropFile = file;
  }
  const inlineImages = includeImages ? Object.keys(images) : [];
  return {
    text: JSON.stringify({ ...record, inlineImages }),
    images: inlineImages.map(file => ({
      mimeType: 'image/png',
      data: Uint8Array.from(atob(images[file].split(',')[1]), c => c.charCodeAt(0)),
    })),
  };
}

// Crop only the bounding box of the marks. When a review withheld its full
// screen, a later edit has only the crops its original author shared.
async function selectImages(record: SavedReviewRecord, previous: Pictures, image?: string) {
  const selected: Pictures = {};
  const screen = record.screens![0];
  if (record.context?.includeScreenshot && image) selected[screen.imageFile] = image;
  if (!record.context?.includeCrops) return selected;
  const bitmap = new Image();
  if (image) {
    bitmap.src = image;
    await bitmap.decode();
  }
  for (const note of record.notes) {
    const name = 'note-' + note.number + '.png';
    if (!image) {
      if (previous[name]) selected[name] = previous[name];
      continue;
    }
    const rects = note.shapes.map(shapeBounds).filter(rect => rect !== null);
    if (!rects.length) continue;
    const x = Math.max(0, Math.floor(Math.min(...rects.map(rect => rect.x))));
    const y = Math.max(0, Math.floor(Math.min(...rects.map(rect => rect.y))));
    const w = Math.min(screen.size.width, Math.ceil(Math.max(...rects.map(rect => rect.x + rect.width)))) - x;
    const h = Math.min(screen.size.height, Math.ceil(Math.max(...rects.map(rect => rect.y + rect.height)))) - y;
    if (w <= 0 || h <= 0) continue;
    const canvas = document.createElement('canvas');
    canvas.width = w;
    canvas.height = h;
    const scale = bitmap.width / screen.size.width;
    canvas.getContext('2d')!.drawImage(bitmap, x * scale, y * scale, w * scale, h * scale, 0, 0, w, h);
    selected[name] = canvas.toDataURL('image/png');
  }
  return selected;
}

async function savePrivate(device: PreviewDevice, record: SavedReviewRecord, images: Pictures) {
  if (!source.reviewToken || !record.notes.length) return;
  const viewport = record.screens![0].size;
  const layout = device.duo ? 'iPhone Duo · ' + (viewport.width > viewport.height ? 'Inner' : 'Cover') : device.sim.name;
  const report = {
    ...record, name: source.name, kind: source.kind, build: source.build,
    coordinates: 'App points from the top left of the upright display',
    notes: record.notes.map(note => ({ ...note, viewport, layout })),
    images,
    logs: record.context?.includeLogs ? device.logs.slice(-50) : undefined,
    network: record.context?.includeNetwork ? device.network.entries.filter(entry =>
      Date.parse(entry.startedAt) >= Date.now() - 10_000) : undefined,
  };
  const response = await fetch('/reviews', {
    method: 'POST', redirect: 'error',
    headers: { 'Content-Type': 'application/json', 'X-Tether-Review': source.reviewToken },
    body: JSON.stringify(report),
  });
  if (!response.ok) throw new Error('Could not save this review. Try sharing fewer images.');
  const { file } = await response.json();
  device.log('Saved ' + file + '.');
}

export async function review(device: PreviewDevice, tool: string, args: Record<string, unknown>): Promise<ToolOutput> {
  const { sim } = device;
  const subject: ReviewDevice = {
    key: device, title: source.name,
    spec: { id: sim.id, name: sim.name, kind: 'simulator', bundleId: 'web.' + source.build, scale: 1 },
    refs: () => device.snapshot?.screen.width === device.display.size.width
      ? refs(device.snapshot) : { screen: device.display.size, elements: [] },
  };
  const album = pictures.get(device) ?? new Map<string, Pictures>();
  pictures.set(device, album);
  if (tool === 'list_reviews') return listDemoReviews(subject, args);
  if (tool === 'get_review') {
    const result = getDemoReview(subject, args);
    if (result.isError) return result;
    return detail(result, album.get(JSON.parse(result.text).id) ?? {}, args.include_images === true);
  }
  if (writing.has(device)) throw new Error('Wait for this review to finish saving.');
  writing.add(device);
  const undo = reviewCheckpoint(device);
  try {
    const result = saveDemoReview(subject, args, Date.now());
    if (result.isError) return result;
    if (args.remove === true) {
      album.delete(String(args.review_id));
      return result;
    }
    const record: SavedReviewRecord = JSON.parse(result.text);
    const previous = album.get(record.id) ?? {};
    const image = args.review_id ? previous['screen-1.png'] : frozen.get(sim.id);
    const images = await selectImages(record, previous, image);
    await savePrivate(device, record, images);
    album.set(record.id, images);
    frozen.delete(sim.id);
    return detail(result, images, true);
  } catch (error) {
    undo();
    throw error;
  } finally {
    writing.delete(device);
  }
}

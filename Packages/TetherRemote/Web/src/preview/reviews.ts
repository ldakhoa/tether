// Live uses the same saved-review protocol as the browser demo. The frozen
// screenshot is owned by that draft, even if the app changes before Save. A review is also given to
// the agent: as a file of the server's, or as a comment on a shared page.
import { getDemoReview, listDemoReviews, reviewCheckpoint, saveDemoReview, type ReviewDevice } from '../demo/reviews.ts';
import type { ToolOutput } from '../demo/network.ts';
import { formatCopyPrompt, savedNoteToDraft, shapeBounds, type ReviewShape, type SavedReviewRecord } from '../lib/review.ts';
import { forgetNotes, markedPicture, sendNotes } from './claudeNotes.ts';
import { codeOfMark } from './code.ts';
import type { PreviewDevice } from './device.ts';
import { refs } from './elements.ts';
import { frozen, source } from './live.ts';

type Pictures = Record<string, string>;
/** What the protocol has no place for: a review's pictures, and the code that each of its marks is about. */
interface Extras { images: Pictures; code: Map<string, string> }
const albums = new WeakMap<PreviewDevice, Map<string, Extras>>();
const writing = new WeakSet<PreviewDevice>();

/** The code is that of a note's first mark (`codeOfMark`), also once the note has other words or more marks. */
const codeKey = ([shape]: ReviewShape[]) => JSON.stringify(shape && { ...shape, text: undefined });
/** What the comment about a review goes by. */
const notesKey = (device: PreviewDevice, review: string) => device.sim.id + ' ' + review;

function addCode(record: SavedReviewRecord, { code }: Extras) {
  if (!record.context?.includeElements) return;
  for (const note of record.notes) note.code = code.get(codeKey(note.shapes));
}

function detail(result: ToolOutput, extras: Extras | undefined, includeImages: boolean, sent?: string) {
  if (result.isError) return result;
  const record: SavedReviewRecord = { ...JSON.parse(result.text), sent };
  const images = extras?.images ?? {};
  if (extras) addCode(record, extras);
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

/** Sends the notes that are open, or the one that was opened again. */
async function sendToClaude(device: PreviewDevice, record: SavedReviewRecord, args: Record<string, unknown>, images: Pictures) {
  const again = args.note_status as { note: number; status: string } | undefined;
  const notes = record.notes.filter(note => note.status === 'open' && (!again || again.status === 'open' && note.number === again.note));
  if (!notes.length) return undefined;
  const { size } = record.screens![0], image = images['screen-1.png'];
  const lines = [
    formatCopyPrompt({
      reviewId: record.id, deviceName: `${device.sim.name} (${size.width} × ${size.height} points)`, screenTitle: source.name,
      prompt: record.prompt, notes: notes.map(note => savedNoteToDraft(note, record.id)), context: record.context,
    }).trim(),
  ];
  if (record.context?.includeLogs) lines.push('', 'The app’s last log lines:', ...device.logs.slice(-20).map(({ text }) => text));
  return sendNotes(notesKey(device, record.id), lines.join('\n'), image ? markedPicture(image, size, notes) : Promise.resolve(null));
}

export async function review(device: PreviewDevice, tool: string, args: Record<string, unknown>): Promise<ToolOutput> {
  const { sim } = device;
  const subject: ReviewDevice = {
    key: device, title: source.name,
    spec: { id: sim.id, name: sim.name, kind: 'simulator', bundleId: 'web.' + source.build, scale: 1 },
    refs: () => device.snapshot?.screen.width === device.display.size.width
      ? refs(device.snapshot) : { screen: device.display.size, elements: [] },
  };
  const album = albums.get(device) ?? new Map<string, Extras>();
  albums.set(device, album);
  if (tool === 'list_reviews') return listDemoReviews(subject, args);
  if (tool === 'get_review') {
    const result = getDemoReview(subject, args);
    if (result.isError) return result;
    return detail(result, album.get(JSON.parse(result.text).id), args.include_images === true);
  }
  if (writing.has(device)) throw new Error('Wait for this review to finish saving.');
  writing.add(device);
  const undo = reviewCheckpoint(device);
  try {
    const result = saveDemoReview(subject, args, Date.now());
    if (result.isError) return result;
    if (args.remove === true) {
      album.delete(String(args.review_id));
      forgetNotes(notesKey(device, String(args.review_id)));
      return result;
    }
    const record: SavedReviewRecord = JSON.parse(result.text);
    const previous: Extras = album.get(record.id) ?? { images: {}, code: new Map() };
    const image = args.review_id ? previous.images['screen-1.png'] : frozen.get(sim.id);
    const code = new Map(previous.code);
    // Later the app can show something else.
    if (!args.review_id && record.context?.includeElements) {
      await Promise.all(record.notes.map(async ({ shapes }) => {
        const found = await codeOfMark(device, shapes);
        if (found) code.set(codeKey(shapes), found);
      }));
    }
    const extras = { images: await selectImages(record, previous.images, image), code };
    addCode(record, extras);
    await savePrivate(device, record, extras.images);
    const sent = window.claude ? await sendToClaude(device, record, args, extras.images) : undefined;
    album.set(record.id, extras);
    frozen.delete(sim.id);
    return detail(result, extras, true, sent);
  } catch (error) {
    undo();
    throw error;
  } finally {
    writing.delete(device);
  }
}

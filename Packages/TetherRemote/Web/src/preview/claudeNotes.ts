// A shared page has no server that could save a review for an agent. In a Claude Artifact, the review
// becomes a comment on the page and is sent to Claude, which answers below it and edits the app.
import { arrowHeadPoints, shapeAnchor, type SavedReviewNote } from '../lib/review.ts';
import type { Size } from '../types.ts';

// What Claude allows in one comment, in bytes.
const COMMENT_LIMIT = 4000;
// Claude takes a comment only soon after the person has chosen to send it.
const WAIT = 3000;

const late = <T>(work: Promise<T>) => Promise.race([
  work.catch(() => null), new Promise<null>(done => { setTimeout(done, WAIT, null); }),
]);
const comments = () => late(Promise.resolve(window.claude?.use('comments') ?? null));

/** Asks for what sending needs, which takes a moment the first time. */
export function prepareNotes() { void comments(); }

/** The comment about each review, which an edit of that review answers. */
const threads = new Map<string, string>();

/** For a review that was deleted. Another one can get its name. */
export function forgetNotes(review: string) { threads.delete(review); }

const SAVED_HERE = 'Saved on this page only. Copy the review for your agent.';
const REASONS: Record<string, string> = {
  consent_required: 'Allow this page to comment, and then save again. Your notes are still here.',
  rate_limited: 'Claude takes no more notes right now. Save again in a minute.',
  thread_limit: 'This page has no room for another comment. Delete one, and then save again.',
  reply_limit: 'The comment about this review is full. Start a new review.',
};
// It can't be sent from here at all.
const REFUSED = ['forbidden', 'not_granted', 'capability_disabled', 'capability_removed', 'unavailable'];

/** Returns what to tell the person. If it throws, the person keeps the draft and can try again. */
export async function sendNotes(review: string, text: string, picture: Promise<Blob | null>): Promise<string> {
  const store = await comments();
  if (!store) return SAVED_HERE;
  const allowed = await late(store.canSendToClaude());
  const image = await keep(picture);
  const parts = pieces(text + (image ? `\n\nPicture with the marks: asset ${image}` : ''));
  const stage = document.getElementById('stage') ?? document.body;
  const post = async (part: string) => {
    const thread = threads.get(review);
    if (thread) await store.reply(thread, part);
    else threads.set(review, (await store.create({ anchor: await store.anchorFor(stage), text: part })).threadId);
  };
  const send = async () => {
    for (const part of parts.slice(0, -1)) await post(part);
    const last = parts.at(-1)!;
    if (allowed === 'available') {
      const thread = threads.get(review);
      try {
        const target = thread ? { threadId: thread } : { anchor: await store.anchorFor(stage) };
        threads.set(review, (await store.sendToClaude({ ...target, text: last })).threadId);
        return 'Sent to Claude. The answer comes as a comment on this page.';
      } catch (error) {
        if (codeOf(error) !== 'claude_unavailable') throw error;
      }
    }
    await post(last);
    return allowed === 'writers_only' ? 'Posted as a comment for the owner of this page.'
      : 'Posted as a comment. Claude isn’t listening now, so send it from there later.';
  };
  try {
    return await send().catch(error => {
      if (codeOf(error) !== 'not_found' || !threads.delete(review)) throw error;
      // Someone has deleted the comment, so this is a new one.
      return send();
    });
  } catch (error) {
    const code = codeOf(error);
    if (REFUSED.includes(code)) return SAVED_HERE;
    throw new Error(REASONS[code] ?? 'Couldn’t send your notes to Claude. Save again to retry.');
  }
}

const codeOf = (error: unknown) => String((error as { code?: unknown } | null)?.code);

/** Stores the picture beside the page, if the person may do that there, and returns its identifier. */
async function keep(picture: Promise<Blob | null>) {
  let given = false;
  const id = await late(Promise.all([window.claude?.use('assets'), picture]).then(async ([assets, blob]) => {
    if (!assets || !blob) return null;
    const stored = await assets.upload(blob);
    // No comment names a picture that came too late.
    if (given) void assets.delete(stored.id);
    return stored.id;
  }));
  given = true;
  return id;
}

/** Splits a text that is too long for one comment, between lines where it can. */
export function pieces(text: string, limit = COMMENT_LIMIT) {
  const size = (part: string) => new TextEncoder().encode(part).length;
  const found: string[] = [];
  let current = '';
  for (const line of text.split('\n')) {
    let rest = line;
    while (size(rest) > limit) {
      if (current) found.push(current);
      current = '';
      // A character takes at most four bytes.
      const [start] = rest.match(new RegExp(`^.{1,${Math.floor(limit / 4)}}`, 'u'))!;
      found.push(start);
      rest = rest.slice(start.length);
    }
    const longer = current ? current + '\n' + rest : rest;
    if (size(longer) > limit) {
      found.push(current);
      current = rest;
    } else current = longer;
  }
  return [...found, current].map(part => part.trim()).filter(Boolean);
}

/** The screen with the marks on it, no larger than it has to be to read it. */
export async function markedPicture(image: string, size: Size, notes: SavedReviewNote[]): Promise<Blob | null> {
  const screen = new Image();
  screen.src = image;
  await screen.decode();
  const canvas = document.createElement('canvas'), scale = Math.min(2, screen.width / size.width);
  Object.assign(canvas, { width: size.width * scale, height: size.height * scale });
  const context = canvas.getContext('2d')!;
  context.scale(scale, scale);
  context.drawImage(screen, 0, 0, size.width, size.height);
  Object.assign(context, { lineWidth: 2.3, lineCap: 'round', lineJoin: 'round', textAlign: 'center', textBaseline: 'middle' });
  const line = (points: string) => context.stroke(new Path2D('M' + points));
  for (const { number, shapes } of notes) {
    for (const shape of shapes) {
      context.strokeStyle = context.fillStyle = shape.color;
      if (shape.kind === 'rect') context.strokeRect(shape.frame.x, shape.frame.y, shape.frame.width, shape.frame.height);
      if (shape.kind === 'freehand') line(shape.points.map(({ x, y }) => `${x},${y}`).join(' '));
      if (shape.kind === 'arrow') {
        line(`${shape.from.x},${shape.from.y} ${shape.to.x},${shape.to.y}`);
        line(arrowHeadPoints(shape.from, shape.to));
      }
      const { x, y } = shapeAnchor(shape)!;
      context.beginPath();
      context.arc(x, y, 10.5, 0, 2 * Math.PI);
      context.fill();
      context.fillStyle = 'white';
      context.font = '700 11px system-ui';
      context.fillText(String(number), x, y);
    }
  }
  return new Promise(done => { canvas.toBlob(done, 'image/jpeg', 0.85); });
}

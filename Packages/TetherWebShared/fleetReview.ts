import { fleetRequest } from './fleetRequest.ts';

export const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/webp'];
const MAX_IMAGE_BYTES = 5 * 1024 * 1024;

export interface BuildComment {
  canDelete?: boolean;
  picture?: string;
  id: number;
  author: string;
  body: string;
  createdAt: number;
  image: string | null;
}

export interface BuildRecording {
  id: number;
  author: string;
  createdAt: number;
  expiresAt: number;
  fileSize: number;
  url: string;
}

function positive(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0;
}

function timestamp(value: unknown): value is number {
  return positive(value) && value <= 8_640_000_000_000;
}

function requireBuild(id: number) {
  if (!positive(id)) throw new Error('Choose a build to review.');
}

export function commentPath(buildId: number, commentId: number) {
  requireBuild(buildId);
  if (!positive(commentId)) throw new Error('Choose a comment.');
  return `/?build=${buildId}#comment-${commentId}`;
}

export async function readComments(buildId: number, signal: AbortSignal): Promise<BuildComment[]> {
  requireBuild(buildId);
  const response = await fleetRequest(`comments?build_id=${buildId}`, signal);
  const items = await response.json();
  signal.throwIfAborted();
  const invalid = 'The fleet returned invalid comments.';
  if (!Array.isArray(items)) throw new Error(invalid);
  return items.map(item => {
    if (!positive(item?.id) || !timestamp(item.created_at) || typeof item.author !== 'string'
      || typeof item.body !== 'string' || !Array.isArray(item.attachments) || item.attachments.length > 1) {
      throw new Error(invalid);
    }
    const image = item.attachments.length ? `/api/v1/comments/${item.id}/image` : null;
    const attachment = item.attachments[0];
    if (image && (attachment?.id !== item.id || attachment.file_path !== image || !IMAGE_TYPES.includes(attachment.mime))) {
      throw new Error(invalid);
    }
    const picture = typeof item.authorPicture === 'string'
      && /^\/api\/v1\/people\/[a-zA-Z0-9_-]+\/picture\/[a-zA-Z0-9_-]+$/.test(item.authorPicture) ? item.authorPicture : null;
    return { id: item.id, author: item.author, body: item.body, createdAt: item.created_at, image,
      ...(item.can_delete === true ? { canDelete: true } : {}), ...(picture ? { picture } : {}) };
  });
}

export async function deleteComment(item: BuildComment, signal: AbortSignal) {
  if (!positive(item.id) || item.canDelete !== true) throw Error('Choose a comment you can delete.');
  const result = await fleetRequest('comments/' + item.id, signal, 'DELETE');
  const reply = await result.json().catch(() => null);
  signal.throwIfAborted();
  if (reply?.ok !== true) throw Error('Deletion was not confirmed. Refresh the review to check.');
}

export function imageProblem(file: File): string | null {
  if (!IMAGE_TYPES.includes(file.type)) return 'Choose a PNG, JPEG or WebP image.';
  if (file.size === 0 || file.size > MAX_IMAGE_BYTES) return 'Choose a nonempty image up to 5 MB.';
  return null;
}

export async function postComment(buildId: number, draft: string, image: File | null, signal: AbortSignal): Promise<number> {
  requireBuild(buildId);
  const body = draft.trim();
  if ((!body && !image) || body.includes('\0') || Array.from(body).length > 10_000) {
    throw new Error('Add an image or a comment of up to 10,000 characters.');
  }
  const form = new FormData();
  form.set('build_id', String(buildId));
  form.set('body', body);
  if (image) {
    const problem = imageProblem(image);
    if (problem) throw new Error(problem);
    form.append('attachment', image, `image.${image.type.split('/')[1]}`);
  }
  const response = await fleetRequest('comments', signal, form);
  const result = await response.json();
  signal.throwIfAborted();
  if (!positive(result?.id)) throw new Error('Refresh to check if the comment was posted.');
  return result.id;
}

export async function readRecordings(buildId: number, signal: AbortSignal): Promise<BuildRecording[]> {
  requireBuild(buildId);
  const response = await fleetRequest(`recordings?buildId=${buildId}`, signal);
  const items = await response.json();
  signal.throwIfAborted();
  const invalid = 'The fleet returned invalid recordings.';
  if (!Array.isArray(items)) throw new Error(invalid);
  return items.map(item => {
    if (!positive(item?.id) || item.buildId !== buildId || !timestamp(item.createdAt) || !timestamp(item.expiresAt)
      || item.expiresAt <= item.createdAt || !positive(item.fileSize) || typeof item.author !== 'string'
      || !['video/mp4', 'video/webm'].includes(item.mime) || item.url !== `/api/v1/recordings/${item.id}`) {
      throw new Error(invalid);
    }
    return item;
  });
}

export function dayLabel(posted: Date, today: Date): string {
  if (posted.toDateString() === today.toDateString()) return 'Today';
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  return posted.toDateString() === yesterday.toDateString() ? 'Yesterday' : posted.toLocaleDateString();
}

export function recordingExpiry(expiresAt: number, now: number): string | null {
  const seconds = expiresAt - now;
  if (seconds <= 0) return null;
  if (seconds >= 86400) return `Expires in ${Math.floor(seconds / 86400)}d`;
  if (seconds >= 3600) return `Expires in ${Math.floor(seconds / 3600)}h`;
  return `Expires in ${Math.ceil(seconds / 60)}m`;
}

// What Tether's preview says to the app it shows, and what the app answers. Every side takes these
// types from here: the page (screen.ts, device.ts), and on an exported page also hosted.js, which
// passes the commands on, and screen.js, which answers them inside the app's frame. Both are in
// Tools/tether-preview/swiftui and are checked against this file by tsconfig.preview.json. On a
// server, render.py checks and answers the same commands.
import type { TouchPhase } from '../lib/input.ts';
import type { Point, Rect, Size } from '../types.ts';

export interface Preferences extends Look { appearance: 'light' | 'dark'; reduceMotion: boolean; contrast: boolean }

/** What an app reads from the system besides media queries, such as `accessibility-large` and `de-DE`. Empty is the browser's own. */
export interface Look { textSize: string; language: string }

/** Input for the app. Points go from 0 to 1 across the display as the app has it, upright. */
export type AppInput =
  | { action: 'pointer'; phase: TouchPhase } & Point
  | { action: 'tap' } & Point
  | { action: 'type'; text: string }
  /** One key, by the name a browser gives it. */
  | { action: 'key'; key: string }
  /** Keys as agents write them, such as `cmd+a`, one after the other. */
  | { action: 'keys'; sequence: string[] }
  | { action: 'settings' } & Preferences
  /** Shows one of the app's previews in its place, or the app again if the identifier is empty. */
  | { action: 'preview' } & ChosenPreview;

export type AppRequest = AppInput | { action: 'screenshot' | 'elements' | 'previews' }
  /** Which code made what is at a point. Answers with a list of `CodeView`s. */
  | { action: 'code' } & Point;

/** A view on the screen, and where the app's source has it. An edit can move the line, but not change its `mark`. */
export interface CodeView { name: string; file: string; line: number; mark: number; frame: Rect }

/** A `#Preview` or `PreviewProvider` in the app's source (swiftui/hot/HotPreviews.swift). */
export interface AppPreview { id: string; name?: string; file: string; line: number; isLandscape: boolean }

/** An edit can rename a preview, so that only its `line` tells which one it is when the app opens again. */
export interface ChosenPreview { id: string; line?: number }

/** What an app answers to `previews`. */
export interface AppPreviews { shown?: string; previews: AppPreview[]; languages: string[] }

/** What the page asks of a server at `/screen`, where a frame is a JPEG of the app. */
export type ServerRequest = AppRequest | { action: 'frame' };

/** The simulator's screen that a command is for, and the size its app has to have. */
export interface AppScreen extends Size { screen: string; build: string }

/** What the page sends to `/screen`. `tab` lets a server give up the screens of a tab that is gone. */
export type ServerCommand = AppScreen & ServerRequest & { tab?: string };
export type CloseCommand = Omit<AppScreen, keyof Size> & { action: 'close'; tab?: string };

/** Asks an app in this page for its picture. */
export interface PictureRequest {
  action: 'picture';
  /** What the last picture showed. Without it, the app is drawn once it has its new size. */
  shown?: string;
  /** Pixels for each point. */
  density: number;
}

/** The app's picture. `shown` names what it shows, and only the side that made it reads the name. */
export interface Picture { bitmap: ImageBitmap; shown: string }

/** What an app in this page answers in its frame. */
export type AppCommand = AppScreen & (AppRequest | PictureRequest);

/** One of the things that make up an app whose source is followed (swiftui/hot/engine.py). */
export interface AppPart { kind: 'assets' | 'library' | 'app' | 'edit' | 'lines'; code: string; forget: string[] }

interface ArtifactAnchor { path: string; x: number; y: number }
/** The comments on a Claude Artifact. The error of a refused call has a `code`. */
interface ArtifactComments {
  canSendToClaude(): Promise<'available' | 'writers_only' | 'no_session' | 'off'>;
  anchorFor(element: Element): Promise<ArtifactAnchor>;
  create(comment: { anchor: ArtifactAnchor; text: string }): Promise<{ threadId: string }>;
  reply(threadId: string, text: string): Promise<unknown>;
  /** Posts a comment, and Claude answers it. */
  sendToClaude(comment: ({ anchor: ArtifactAnchor } | { threadId: string }) & { text: string }): Promise<{ threadId: string }>;
}
interface ArtifactAssets { upload(file: Blob): Promise<{ id: string }>; delete(id: string): Promise<unknown> }
interface ArtifactDocument { exists: boolean; data(): unknown }
interface ArtifactData {
  doc(path: string): { get(): Promise<ArtifactDocument> };
  collection(path: string): {
    onSnapshot(changed: (found: { docs: ArtifactDocument[] }) => void, failed: (error: unknown) => void): () => void;
  };
}

/** From the page to the app's frame. A `tether:screen` message brings a port for its `AppAnswer`. */
export type PageMessage =
  /** The whole app for a frame that waits for it, or the edits that a running app does not have. */
  | { type: 'tether:load'; parts: AppPart[] }
  /** How to open the app, for a frame that waits for its parts: with which preview in its place, and how it looks. */
  | { type: 'tether:open'; preview: ChosenPreview; look: Look }
  | { type: 'tether:screen'; command: AppCommand }
  /** One of the page's animation frames, in milliseconds since 1970. */
  | { type: 'tether:frame'; time: number };

/**
 * From the app's frame to the page: it runs, it failed, it waits for an animation frame, or it has no
 * app yet and waits for its parts.
 */
export type AppMessage = { type: 'tether:app'; failed?: string } | { type: 'tether:frame' } | { type: 'tether:waiting' };

export type AppAnswer = { result: Blob | Picture | null } | { error: string };

declare global {
  interface Window {
    /** Lists the visible elements of the app's page (accessibility.js). */
    readElements(root: Element): unknown;
    /** Shows a preview, and lists them as JSON. There while an app's source is followed (hot/hot.js). */
    tetherShow?(preview: ChosenPreview): Promise<void>;
    tetherPreviews?(): Promise<string>;
    /** Changes the text size and language. There while an app's source is followed, too. */
    tetherLook?(look: Look): Promise<void>;
    /** The views at a point as JSON, from the innermost to the outermost, and the same as `code` in the elements. */
    tetherCode?(x: number, y: number): Promise<string>;
    tetherElements?(found: unknown): unknown;
    /** Read by SwiftUIWeb as it starts. */
    __swiftuiwebGLConfig?: { mode: 'blit' };
    /** SwiftUIWeb's WebGL 2 painter, which counts the frames it has drawn. */
    __swiftuiwebGL?: { frames: number };
    /**
     * Set by hosted.js on an exported page, where the app runs in the page itself. It gives the app's
     * picture without encoding it as soon as the app has drawn something other than what `shown` names,
     * or null if that takes longer than a moment.
     */
    tetherPicture?: (command: AppScreen & PictureRequest) => Promise<Picture | null>;
    /** There in a Claude Artifact. The database has the edits of a shared app (swiftui/hosted.js). */
    claude?: {
      use(name: 'db'): Promise<ArtifactData | null>;
      use(name: 'comments'): Promise<ArtifactComments | null>;
      use(name: 'assets'): Promise<ArtifactAssets | null>;
    };
  }
}

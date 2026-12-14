// 3D iPhone Duo projection maths, hit-testing and WebGL2 screen-warping renderer for the browser
// client. Pairs with `Foldable3DAnimator` on the Mac host (protocol version 4; the shells carry the
// time to show them at from version 7).

import { bench } from './bench.ts';
import { ANDROID_FOLD_FRAGMENT_SHADER, androidFoldFrame, interpolateFold } from './androidFold3d.ts';
import type { AndroidFoldFrame, AndroidFoldPose } from './androidFold3d.ts';
import { ShellClock } from './shellClock.ts';
import { ShellDecoder } from './shellDecoder.ts';
import type { ShellPixels } from './shellPng.ts';
import { treePoint, treeTurns, turnRect } from './tools.ts';
import type { ElementHighlight, HardwareButton, Point, Rect, Size } from '../types.ts';

/** The first protocol version that carries host-rendered 3D foldable model frames. */
export const FOLDABLE_3D_PROTOCOL_VERSION = 4;

export type RenderedFoldFrame = FoldableModelFrame | AndroidFoldFrame;

export interface FoldableScreenMesh {
  xs: readonly number[];
  ys: readonly number[];
  screenColStart: number;
  screenColEnd: number;
  screenRowStart: number;
  screenRowEnd: number;
  screenX: number;
  screenY: number;
  screenWidth: number;
  screenHeight: number;
  points: readonly number[];
  depths: readonly number[];
  outline: readonly number[];
  displayWidth: number;
  displayHeight: number;
}

export interface FoldableButtonRegion {
  button: HardwareButton;
  outline: readonly number[];
  centreX: number;
  centreY: number;
  depth: number;
}

export interface FoldableModelFrame {
  streamId: number;
  sequence: number;
  activeDisplay: 'cover' | 'inner';
  previewingOpening: boolean;
  hingeAngle: number;
  settled: boolean;
  viewWidth: number;
  viewHeight: number;
  shellPng: Uint8Array<ArrayBuffer>;
  shellX: number;
  shellY: number;
  shellWidth: number;
  shellHeight: number;
  screen: FoldableScreenMesh | null;
  outgoing: FoldableScreenMesh | null;
  buttons: readonly FoldableButtonRegion[];
  /**
   * When to show the shell, in microseconds on the host's animation clock (protocol version 7).
   * Absent from an older host: the shell is shown when it arrives.
   */
  presentationUs?: number;
}

/**
 * A shell's decoded picture: its pixels from the page's own decoder, or a bitmap from the
 * browser's where that one cannot be used.
 */
type ShellPicture = ShellPixels | ImageBitmap;

interface PendingShell {
  frame: FoldableModelFrame;
  picture: ShellPicture | null;
}

function closePicture(picture: ShellPicture | null): void {
  if (picture && 'close' in picture) picture.close();
}

// Room for the shells the host renders ahead (about 50 ms) plus the page's buffer of two refreshes,
// with some to spare for a burst after a stall.
const MODEL_QUEUE_LIMIT = 12;

interface AnisotropyInfo {
  ext: EXT_texture_filter_anisotropic;
  level: number;
}

interface ScreenUniforms {
  viewSize: WebGLUniformLocation | null;
  black: WebGLUniformLocation | null;
  video: WebGLUniformLocation | null;
  mask: WebGLUniformLocation | null;
}

interface ShellUniforms {
  viewSize: WebGLUniformLocation | null;
  shell: WebGLUniformLocation | null;
}

// MARK: - Projection maths (mirrors FoldableProjection.swift)

function cell(value: number, lines: readonly number[]): [number, number] {
  let low = 0;
  let high = lines.length - 1;
  while (high - low > 1) {
    const mid = (low + high) >> 1;
    if (lines[mid] <= value) low = mid;
    else high = mid;
  }
  const width = lines[low + 1] - lines[low];
  return [low, width > 0 ? (value - lines[low]) / width : 0];
}

function gridPoint(mesh: FoldableScreenMesh, col: number, row: number): Point {
  const index = (row * mesh.xs.length + col) * 2;
  return { x: mesh.points[index], y: mesh.points[index + 1] };
}

/** Newton-Raphson inversion of a bilinear quad over top (a, b) and bottom (c, d). */
export function invertBilinear(
  px: number,
  py: number,
  a: Point,
  b: Point,
  c: Point,
  d: Point,
): { s: number; t: number } | null {
  let s = 0.5;
  let t = 0.5;
  for (let iter = 0; iter < 12; iter += 1) {
    const omS = 1 - s;
    const omT = 1 - t;
    const x = omT * (omS * a.x + s * b.x) + t * (omS * c.x + s * d.x) - px;
    const y = omT * (omS * a.y + s * b.y) + t * (omS * c.y + s * d.y) - py;
    const dxs = omT * (b.x - a.x) + t * (d.x - c.x);
    const dys = omT * (b.y - a.y) + t * (d.y - c.y);
    const dxt = omS * (c.x - a.x) + s * (d.x - b.x);
    const dyt = omS * (c.y - a.y) + s * (d.y - b.y);
    const det = dxs * dyt - dxt * dys;
    if (Math.abs(det) <= 1e-12) return null;
    const ds = (x * dyt - y * dxt) / det;
    const dt = (dxs * y - dys * x) / det;
    s -= ds;
    t -= dt;
    if (Math.abs(ds) < 1e-9 && Math.abs(dt) < 1e-9) break;
  }
  return Number.isFinite(s) && Number.isFinite(t) ? { s, t } : null;
}

/** Where a flat canvas point lands in the stage (CSS points). */
export function viewPoint(mesh: FoldableScreenMesh, flatX: number, flatY: number): Point {
  const [col, s] = cell(flatX, mesh.xs);
  const [row, t] = cell(flatY, mesh.ys);
  const a = gridPoint(mesh, col, row);
  const b = gridPoint(mesh, col + 1, row);
  const c = gridPoint(mesh, col, row + 1);
  const d = gridPoint(mesh, col + 1, row + 1);
  return {
    x: (1 - t) * ((1 - s) * a.x + s * b.x) + t * ((1 - s) * c.x + s * d.x),
    y: (1 - t) * ((1 - s) * a.y + s * b.y) + t * ((1 - s) * c.y + s * d.y),
  };
}

/** The flat canvas point seen at `(viewX, viewY)` in stage CSS points; nearest depth wins. */
export function flatPoint(mesh: FoldableScreenMesh, viewX: number, viewY: number): Point {
  const cols = mesh.xs.length;
  const rows = mesh.ys.length;
  let best: { col: number; row: number; s: number; t: number; depth: number } | null = null;
  let nearest = { col: 0, row: 0, distance: Infinity };

  for (let row = 0; row < rows - 1; row += 1) {
    for (let col = 0; col < cols - 1; col += 1) {
      const a = gridPoint(mesh, col, row);
      const b = gridPoint(mesh, col + 1, row);
      const c = gridPoint(mesh, col, row + 1);
      const d = gridPoint(mesh, col + 1, row + 1);
      const minX = Math.min(a.x, b.x, c.x, d.x);
      const maxX = Math.max(a.x, b.x, c.x, d.x);
      const minY = Math.min(a.y, b.y, c.y, d.y);
      const maxY = Math.max(a.y, b.y, c.y, d.y);
      const cx = (minX + maxX) / 2;
      const cy = (minY + maxY) / 2;
      const dist = Math.hypot(viewX - cx, viewY - cy);
      if (dist < nearest.distance) nearest = { col, row, distance: dist };
      if (viewX < minX - 0.01 || viewX > maxX + 0.01 || viewY < minY - 0.01 || viewY > maxY + 0.01) {
        continue;
      }
      const inv = invertBilinear(viewX, viewY, a, b, c, d);
      if (!inv || inv.s < -1e-4 || inv.s > 1 + 1e-4 || inv.t < -1e-4 || inv.t > 1 + 1e-4) {
        continue;
      }
      const i = row * cols + col;
      const depth = (mesh.depths[i] + mesh.depths[i + 1] + mesh.depths[i + cols] + mesh.depths[i + cols + 1]) / 4;
      if (!best || depth < best.depth) {
        best = { col, row, s: inv.s, t: inv.t, depth };
      }
    }
  }
  const toFlat = (col: number, row: number, s: number, t: number): Point => ({
    x: mesh.xs[col] + s * (mesh.xs[col + 1] - mesh.xs[col]),
    y: mesh.ys[row] + t * (mesh.ys[row + 1] - mesh.ys[row]),
  });
  if (best) return toFlat(best.col, best.row, best.s, best.t);
  const { col, row } = nearest;
  const inv = invertBilinear(
    viewX,
    viewY,
    gridPoint(mesh, col, row),
    gridPoint(mesh, col + 1, row),
    gridPoint(mesh, col, row + 1),
    gridPoint(mesh, col + 1, row + 1),
  ) ?? { s: 0.5, t: 0.5 };
  return toFlat(col, row, inv.s, inv.t);
}

/** Even-odd point-in-polygon check for flat `[x0, y0, x1, y1, ...]` vertices. */
export function pointInPolygon(x: number, y: number, coords: readonly number[]): boolean {
  const n = coords.length >> 1;
  if (n < 3) return false;
  let inside = false;
  for (let i = 0, j = n - 1; i < n; j = i, i += 1) {
    const ax = coords[i * 2];
    const ay = coords[i * 2 + 1];
    const bx = coords[j * 2];
    const by = coords[j * 2 + 1];
    if ((ay > y) !== (by > y) && x < ((bx - ax) * (y - ay)) / (by - ay) + ax) {
      inside = !inside;
    }
  }
  return inside;
}

function pointToSegmentDistance(
  px: number,
  py: number,
  ax: number,
  ay: number,
  bx: number,
  by: number,
): number {
  const dx = bx - ax;
  const dy = by - ay;
  const lenSq = dx * dx + dy * dy;
  const t = lenSq > 0 ? Math.min(1, Math.max(0, ((px - ax) * dx + (py - ay) * dy) / lenSq)) : 0;
  return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}

/** Maps a stage CSS point to normalised native coordinates `(0…1)`, or undefined if off-screen. */
export function viewToNative3D(
  mesh: FoldableScreenMesh | null | undefined,
  viewX: number,
  viewY: number,
  clamped = false,
): Point | undefined {
  if (!mesh || !(mesh.screenWidth > 0) || !(mesh.screenHeight > 0)) return undefined;
  const flat = flatPoint(mesh, viewX, viewY);
  const nx = (flat.x - mesh.screenX) / mesh.screenWidth;
  const ny = (flat.y - mesh.screenY) / mesh.screenHeight;
  if (!clamped) {
    if (nx < 0 || nx > 1 || ny < 0 || ny > 1) return undefined;
    if (mesh.outline?.length >= 6 && !pointInPolygon(nx, ny, mesh.outline)) return undefined;
    return { x: nx, y: ny };
  }
  return { x: Math.min(1, Math.max(0, nx)), y: Math.min(1, Math.max(0, ny)) };
}

/** Maps normalised native display coordinates `(0…1)` to a stage CSS point. */
export function nativeToView3D(mesh: FoldableScreenMesh, nx: number, ny: number): Point {
  return viewPoint(mesh, mesh.screenX + nx * mesh.screenWidth, mesh.screenY + ny * mesh.screenHeight);
}

/** Hardware button hit-test matching `FoldableButtonOutline.contains(_:slop:)`. */
export function hitTestButtons(
  buttons: readonly FoldableButtonRegion[] | null | undefined,
  viewX: number,
  viewY: number,
  slop = 6,
): HardwareButton | null {
  if (!buttons?.length) return null;
  let best: FoldableButtonRegion | null = null;
  for (const region of buttons) {
    const coords = region.outline ?? [];
    const n = coords.length >> 1;
    let hit = false;
    if (n < 3) {
      hit = Math.hypot(viewX - region.centreX, viewY - region.centreY) <= slop;
    } else if (pointInPolygon(viewX, viewY, coords)) {
      hit = true;
    } else {
      for (let i = 0; i < n; i += 1) {
        const j = (i + 1) % n;
        if (pointToSegmentDistance(
          viewX, viewY, coords[i * 2], coords[i * 2 + 1], coords[j * 2], coords[j * 2 + 1],
        ) <= slop) {
          hit = true;
          break;
        }
      }
    }
    if (hit && (!best || region.depth < best.depth)) best = region;
  }
  return best?.button ?? null;
}

function uprightToNativeUnit(ux: number, uy: number, quarterTurns: number): Point {
  switch (((quarterTurns % 4) + 4) % 4) {
    case 1: return { x: uy, y: 1 - ux };
    case 2: return { x: 1 - ux, y: 1 - uy };
    case 3: return { x: 1 - uy, y: ux };
    default: return { x: ux, y: uy };
  }
}

function nativeToUprightUnit(nx: number, ny: number, quarterTurns: number): Point {
  switch (((quarterTurns % 4) + 4) % 4) {
    case 1: return { x: 1 - ny, y: nx };
    case 2: return { x: 1 - nx, y: 1 - ny };
    case 3: return { x: ny, y: 1 - nx };
    default: return { x: nx, y: ny };
  }
}

/** Maps a click on the 3D surface to accessibility tree coordinates, or null if off-screen. */
export function treePointForView3D(
  mesh: FoldableScreenMesh,
  viewX: number,
  viewY: number,
  treeScreen: Size,
  turns = 0,
): Point | null {
  const native = viewToNative3D(mesh, viewX, viewY, false);
  if (!native) return null;
  const quarter = ((turns % 4) + 4) % 4;
  const upright = nativeToUprightUnit(native.x, native.y, quarter);
  const uprightW = quarter % 2 ? mesh.displayHeight : mesh.displayWidth;
  const uprightH = quarter % 2 ? mesh.displayWidth : mesh.displayHeight;
  return treePoint(
    upright.x * uprightW,
    upright.y * uprightH,
    treeScreen,
    { x: 0, y: 0, width: uprightW, height: uprightH },
    quarter,
  );
}

/** Projects an accessibility element's rectangle as a curved polygon in stage CSS points. */
export function elementPolygon3D(
  mesh: FoldableScreenMesh | null | undefined,
  frame: Rect | null | undefined,
  treeScreen: Size | null | undefined,
  turns = 0,
  segmentsPerEdge = 12,
): Point[] | null {
  if (!mesh || !frame || !treeScreen) return null;
  const quarter = ((turns % 4) + 4) % 4;
  const uprightW = quarter % 2 ? mesh.displayHeight : mesh.displayWidth;
  const uprightH = quarter % 2 ? mesh.displayWidth : mesh.displayHeight;
  const turn = treeTurns(treeScreen, { width: uprightW, height: uprightH }, quarter);
  const turned = turnRect(frame, treeScreen.width, treeScreen.height, turn);
  const x0 = turned.rect.x / turned.width;
  const y0 = turned.rect.y / turned.height;
  const x1 = (turned.rect.x + Math.max(turned.rect.width, 0.5)) / turned.width;
  const y1 = (turned.rect.y + Math.max(turned.rect.height, 0.5)) / turned.height;

  const edges: ReadonlyArray<[number, number, number, number]> = [
    [x0, y0, x1, y0],
    [x1, y0, x1, y1],
    [x1, y1, x0, y1],
    [x0, y1, x0, y0],
  ];
  const poly: Point[] = [];
  for (const [ax, ay, bx, by] of edges) {
    for (let step = 0; step < segmentsPerEdge; step += 1) {
      const t = step / segmentsPerEdge;
      const ux = ax + (bx - ax) * t;
      const uy = ay + (by - ay) * t;
      const n = uprightToNativeUnit(ux, uy, quarter);
      poly.push(nativeToView3D(mesh, n.x, n.y));
    }
  }
  return poly;
}

/** Builds interleaved `[posX, posY, u, v]` vertices and triangle indices for WebGL2 warping. */
export function buildScreenGeometry(mesh: FoldableScreenMesh, includeBody = false): { vertices: Float32Array; indices: Uint16Array } {
  const c0 = includeBody ? 0 : mesh.screenColStart;
  const c1 = includeBody ? mesh.xs.length - 1 : mesh.screenColEnd;
  const r0 = includeBody ? 0 : mesh.screenRowStart;
  const r1 = includeBody ? mesh.ys.length - 1 : mesh.screenRowEnd;
  const colCount = c1 - c0 + 1;
  const rowCount = r1 - r0 + 1;
  const left = mesh.xs[mesh.screenColStart];
  const width = mesh.xs[mesh.screenColEnd] - left || 1;
  const top = mesh.ys[mesh.screenRowStart];
  const height = mesh.ys[mesh.screenRowEnd] - top || 1;
  const gridCols = mesh.xs.length;

  const vertices = new Float32Array(colCount * rowCount * 4);
  let vi = 0;
  for (let row = r0; row <= r1; row += 1) {
    const v = (mesh.ys[row] - top) / height;
    for (let col = c0; col <= c1; col += 1) {
      const u = (mesh.xs[col] - left) / width;
      const pi = (row * gridCols + col) * 2;
      vertices[vi++] = mesh.points[pi];
      vertices[vi++] = mesh.points[pi + 1];
      vertices[vi++] = u;
      vertices[vi++] = v;
    }
  }

  const indices = new Uint16Array((colCount - 1) * (rowCount - 1) * 6);
  let ii = 0;
  for (let row = 0; row < rowCount - 1; row += 1) {
    for (let col = 0; col < colCount - 1; col += 1) {
      const a = row * colCount + col;
      const b = a + 1;
      const c = a + colCount;
      const d = c + 1;
      indices[ii++] = a;
      indices[ii++] = b;
      indices[ii++] = d;
      indices[ii++] = a;
      indices[ii++] = d;
      indices[ii++] = c;
    }
  }
  return { vertices, indices };
}

// MARK: - WebGL2 3D Renderer

const VERTEX_SHADER = `#version 300 es
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
uniform vec2 u_viewSize;
out vec2 v_uv;
void main() {
  vec2 ndc = (a_pos / u_viewSize) * 2.0 - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
  v_uv = a_uv;
}
`;

const SCREEN_FRAGMENT_SHADER = `#version 300 es
precision mediump float;
in vec2 v_uv;
uniform sampler2D u_video;
uniform sampler2D u_mask;
uniform float u_black;
out vec4 fragColor;
void main() {
  float m = texture(u_mask, v_uv).a;
  if (m < 0.01) discard;
  vec3 rgb = mix(texture(u_video, v_uv).rgb, vec3(0.0), u_black);
  fragColor = vec4(rgb * m, m);
}
`;

const SHELL_FRAGMENT_SHADER = `#version 300 es
precision mediump float;
in vec2 v_uv;
uniform sampler2D u_shell;
out vec4 fragColor;
void main() {
  fragColor = texture(u_shell, v_uv);
}
`;

function compileProgram(gl: WebGL2RenderingContext, vsSource: string, fsSource: string): WebGLProgram {
  const compile = (type: number, source: string): WebGLShader => {
    const shader = gl.createShader(type);
    if (!shader) throw new Error('WebGL createShader failed');
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      const info = gl.getShaderInfoLog(shader);
      gl.deleteShader(shader);
      throw new Error(`WebGL shader error: ${info}`);
    }
    return shader;
  };
  const vs = compile(gl.VERTEX_SHADER, vsSource);
  const fs = compile(gl.FRAGMENT_SHADER, fsSource);
  const program = gl.createProgram();
  if (!program) throw new Error('WebGL createProgram failed');
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(program);
    gl.deleteProgram(program);
    throw new Error(`WebGL link error: ${info}`);
  }
  return program;
}

function androidProgram(gl: WebGL2RenderingContext) {
  const program = compileProgram(gl, VERTEX_SHADER, ANDROID_FOLD_FRAGMENT_SHADER);
  return {
    program,
    viewSize: gl.getUniformLocation(program, 'u_viewSize'),
    size: gl.getUniformLocation(program, 'u_size'),
    insets: gl.getUniformLocation(program, 'u_insets'),
    radii: gl.getUniformLocation(program, 'u_radii'),
    details: gl.getUniformLocation(program, 'u_details'),
    bend: gl.getUniformLocation(program, 'u_bend'),
    video: gl.getUniformLocation(program, 'u_video'),
  };
}

function makeTexture(
  gl: WebGL2RenderingContext,
  linearMipmap = false,
  anisotropy: AnisotropyInfo | null = null,
): WebGLTexture {
  const tex = gl.createTexture();
  if (!tex) throw new Error('WebGL createTexture failed');
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, linearMipmap ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  if (linearMipmap && anisotropy) {
    gl.texParameterf(gl.TEXTURE_2D, anisotropy.ext.TEXTURE_MAX_ANISOTROPY_EXT, anisotropy.level);
  }
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
  if (linearMipmap) gl.generateMipmap(gl.TEXTURE_2D);
  return tex;
}

/** Draws the panel's rounded convex-hull outline mask matching `FoldableModelLayers.outlineMask`. */
function rasterizeOutlineMask(
  outline: readonly number[] | undefined,
  displayWidth: number,
  displayHeight: number,
): HTMLCanvasElement {
  const dw = displayWidth > 0 ? displayWidth : 1024;
  const dh = displayHeight > 0 ? displayHeight : 1024;
  const scale = Math.min(1, 1024 / Math.max(dw, dh));
  const width = Math.max(1, Math.round(dw * scale));
  const height = Math.max(1, Math.round(dh * scale));
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  if (!ctx) return canvas;
  if (!outline || outline.length < 6) {
    ctx.fillStyle = '#ffffff';
    ctx.fillRect(0, 0, width, height);
    return canvas;
  }
  ctx.clearRect(0, 0, width, height);
  ctx.beginPath();
  ctx.moveTo(outline[0] * width, outline[1] * height);
  for (let i = 2; i < outline.length; i += 2) {
    ctx.lineTo(outline[i] * width, outline[i + 1] * height);
  }
  ctx.closePath();
  ctx.fillStyle = '#ffffff';
  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = Math.max(2 * scale, 1.5);
  ctx.lineJoin = 'round';
  ctx.fill();
  ctx.stroke();
  return canvas;
}

async function decodePremultipliedPNG(bytes: Uint8Array<ArrayBuffer>): Promise<ImageBitmap> {
  const blob = new Blob([bytes], { type: 'image/png' });
  try {
    return await createImageBitmap(blob, { premultiplyAlpha: 'premultiply' });
  } catch {
    return createImageBitmap(blob);
  }
}

export class Foldable3DCanvas {
  #canvas: HTMLCanvasElement;
  #overlay: SVGSVGElement | null;
  #onPaint: ((frame: RenderedFoldFrame) => void) | null;
  #gl: WebGL2RenderingContext;
  #screenProg: WebGLProgram;
  #shellProg: WebGLProgram;
  #screenLocs: ScreenUniforms;
  #shellLocs: ShellUniforms;
  #shellVertices = new Float32Array(16);
  #shellIndices = new Uint16Array([0, 1, 2, 0, 2, 3]);
  #vbo: WebGLBuffer;
  #ibo: WebGLBuffer;
  #vao: WebGLVertexArrayObject;
  #videoTextures: { cover: WebGLTexture; inner: WebGLTexture };
  /** The screens whose texture holds a picture of the stream now going (cover or inner). */
  #displaysWithVideo = new Set<'cover' | 'inner'>();
  /**
   * The screens whose texture holds a picture at all, perhaps from the last time that screen was
   * on. A fold shows that picture on the screen turning toward the viewer until the screen's
   * first new one arrives, rather than black: the device lights it a few hundred milliseconds in.
   */
  #displaysWithPicture = new Set<'cover' | 'inner'>();
  #videoDisplay: 'cover' | 'inner' | null = null;
  #shellTex: WebGLTexture;
  #screenMaskTex: WebGLTexture;
  #outgoingMaskTex: WebGLTexture;
  #screenMaskKey = '';
  #outgoingMaskKey = '';
  #frame: RenderedFoldFrame | null = null;
  #androidProgram: ReturnType<typeof androidProgram> | null = null;
  #androidTarget: AndroidFoldPose | null = null;
  #androidRaf = 0;
  #onFoldEnd?: () => void;
  #pendingShells: PendingShell[] = [];
  /** Decodes the shells off the main thread; null where it cannot, and the browser's decoder is used. */
  #decoder: ShellDecoder | null | undefined;
  #lastShellRefresh: number | undefined;
  /** Picks the shell each refresh shows from the presentation times the host stamps. */
  #clock = new ShellClock();
  #rafId = 0;
  #visible = false;
  #decodingSeq = 0;
  #highlight: ElementHighlight | null = null;
  #highlightTurns = 0;
  #destroyed = false;

  static isSupported(): boolean {
    if (typeof document === 'undefined' || typeof globalThis.createImageBitmap !== 'function') return false;
    try {
      const test = document.createElement('canvas');
      return Boolean(test.getContext('webgl2'));
    } catch {
      return false;
    }
  }

  constructor(
    canvas: HTMLCanvasElement,
    overlay: SVGSVGElement | null,
    onPaint: ((frame: RenderedFoldFrame) => void) | null = null,
    onFoldEnd?: () => void,
  ) {
    this.#canvas = canvas;
    this.#overlay = overlay;
    this.#onPaint = onPaint;
    this.#onFoldEnd = onFoldEnd;
    const gl = canvas.getContext('webgl2', {
      alpha: true,
      premultipliedAlpha: true,
      antialias: true,
      desynchronized: true,
    });
    if (!gl) throw new Error('WebGL2 unavailable');
    this.#gl = gl;

    this.#screenProg = compileProgram(gl, VERTEX_SHADER, SCREEN_FRAGMENT_SHADER);
    this.#shellProg = compileProgram(gl, VERTEX_SHADER, SHELL_FRAGMENT_SHADER);
    this.#screenLocs = {
      viewSize: gl.getUniformLocation(this.#screenProg, 'u_viewSize'),
      black: gl.getUniformLocation(this.#screenProg, 'u_black'),
      video: gl.getUniformLocation(this.#screenProg, 'u_video'),
      mask: gl.getUniformLocation(this.#screenProg, 'u_mask'),
    };
    this.#shellLocs = {
      viewSize: gl.getUniformLocation(this.#shellProg, 'u_viewSize'),
      shell: gl.getUniformLocation(this.#shellProg, 'u_shell'),
    };

    const vao = gl.createVertexArray();
    const vbo = gl.createBuffer();
    const ibo = gl.createBuffer();
    if (!vao || !vbo || !ibo) throw new Error('WebGL buffer allocation failed');
    this.#vao = vao;
    this.#vbo = vbo;
    this.#ibo = ibo;
    gl.bindVertexArray(this.#vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.#vbo);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.#ibo);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 16, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 16, 8);
    gl.bindVertexArray(null);

    const anisoExt = (gl.getExtension('EXT_texture_filter_anisotropic')
      || gl.getExtension('WEBKIT_EXT_texture_filter_anisotropic')) as EXT_texture_filter_anisotropic | null;
    const anisotropy: AnisotropyInfo | null = anisoExt
      ? { ext: anisoExt, level: Math.min(8, Number(gl.getParameter(anisoExt.MAX_TEXTURE_MAX_ANISOTROPY_EXT)) || 1) }
      : null;

    this.#videoTextures = {
      cover: makeTexture(gl, true, anisotropy),
      inner: makeTexture(gl, true, anisotropy),
    };
    this.#shellTex = makeTexture(gl, false);
    this.#screenMaskTex = makeTexture(gl, false);
    this.#outgoingMaskTex = makeTexture(gl, false);
  }

  get currentFrame(): RenderedFoldFrame | null {
    return this.#frame ?? (this.#pendingShells[0]?.picture ? this.#pendingShells[0].frame : null);
  }

  get hasFrame(): boolean {
    return this.currentFrame !== null;
  }

  get hasLiveVideo(): boolean {
    const frame = this.currentFrame;
    return Boolean(frame?.screen && !frame.previewingOpening
      && frame.activeDisplay === this.#videoDisplay && this.#displaysWithVideo.has(this.#videoDisplay));
  }

  setVisible(visible: boolean): void {
    this.#visible = Boolean(visible);
    if (!this.#visible) {
      this.#canvas.hidden = true;
      this.#overlay?.setAttribute('hidden', '');
    } else if (this.#pendingShells.some((shell) => shell.picture)) {
      this.#schedulePaint();
    } else if (this.#frame) {
      this.paint();
      this.#updateHighlightSVG();
    }
  }

  /** Resets sequence tracking when a replacement stream starts on resize, keeping the picture up. */
  resetStream(keepPending = false): void {
    this.#clock.reset();
    if (!keepPending) {
      for (const pending of this.#pendingShells) this.#discardShell(pending, 'streamReplaced');
      this.#pendingShells.length = 0;
      this.#lastShellRefresh = undefined;
    }
    this.#decodingSeq = 0;
  }

  /** Follow the video format independently of the shell, whose PNG can finish decoding later. */
  setVideoDisplay(display: 'cover' | 'inner'): void {
    if (display === this.#videoDisplay) return;
    this.#videoDisplay = display;
    this.#displaysWithVideo.delete(display);
  }

  setAndroidPose(pose: AndroidFoldPose): void {
    this.#androidProgram ??= androidProgram(this.#gl);
    const previous = this.#androidTarget;
    if (previous && previous.activeDisplay === pose.activeDisplay && previous.tilt === pose.tilt
      && previous.layout.turns === pose.layout.turns && previous.layout.scale === pose.layout.scale
      && previous.viewWidth === pose.viewWidth && previous.viewHeight === pose.viewHeight
      && previous.layout.screen.width === pose.layout.screen.width && previous.layout.screen.height === pose.layout.screen.height) return;
    this.setVideoDisplay(pose.activeDisplay);
    this.#androidTarget = pose;
    if (this.#androidRaf) cancelAnimationFrame(this.#androidRaf);
    this.#androidRaf = 0;
    if (!this.#frame || !('shape' in this.#frame) || !this.#visible
      || !this.#displaysWithPicture.has(this.#frame.activeDisplay)) {
      this.#frame = androidFoldFrame(pose);
    } else if (this.#frame.activeDisplay === pose.activeDisplay || this.#displaysWithVideo.has(pose.activeDisplay)) {
      this.#moveAndroidFold(pose);
    }
  }

  #moveAndroidFold(target: AndroidFoldPose): void {
    const from = this.#frame;
    if (!from || !('shape' in from)) return;
    const switching = from.activeDisplay !== target.activeDisplay;
    if ((!switching && from.tilt === target.tilt) || globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches) {
      this.#frame = androidFoldFrame(target);
      return;
    }
    const start = performance.now();
    const tick = (now: number) => {
      const fraction = Math.min(1, Math.max(0, (now - start) / (switching ? 320 : 160)));
      this.#frame = androidFoldFrame(fraction === 1 ? target : interpolateFold(from, target, fraction));
      this.paint();
      this.#updateHighlightSVG();
      this.#androidRaf = fraction < 1 ? requestAnimationFrame(tick) : 0;
      if (fraction === 1) this.#onFoldEnd?.();
    };
    this.#androidRaf = requestAnimationFrame(tick);
  }

  /**
   * Uploads a decoded picture in native display orientation and paints at once. Call
   * it from the animation frame that presents the frame, once per refresh at most: the video and
   * any shell frame waiting to be painted go to the screen in the same refresh.
   */
  presentVideo(videoFrame: TexImageSource, refreshMs?: number): void {
    const display = this.#videoDisplay;
    if (this.#destroyed || !display) return;
    const started = bench ? performance.now() : 0;
    this.#uploadVideoSource(this.#videoTextures[display], videoFrame);
    const uploaded = bench ? performance.now() : 0;
    this.#displaysWithVideo.add(display);
    this.#displaysWithPicture.add(display);
    if (this.#androidTarget && !this.#androidRaf && this.#frame?.activeDisplay !== display) {
      this.#moveAndroidFold(this.#androidTarget);
    }
    if (this.#rafId && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.#rafId);
      this.#rafId = 0;
    }
    this.#flushPaint(refreshMs, true);
    if (bench) bench.videoPresentedIn3D(uploaded - started, performance.now() - uploaded);
  }

  /**
   * Accepts a host `FoldableModelFrame`, decodes its cropped shell PNG off the main thread and
   * paints it at the refresh its presentation time falls on (see `ShellClock`).
   */
  async applyFrame(frame: FoldableModelFrame, onApplied?: (frame: FoldableModelFrame) => void): Promise<void> {
    if (this.#destroyed) return;
    if (frame.sequence <= this.#decodingSeq) return;
    this.#decodingSeq = frame.sequence;
    const pending: PendingShell = { frame, picture: null };
    if (this.#pendingShells.length === MODEL_QUEUE_LIMIT) {
      this.#discardShell(this.#pendingShells.shift()!, 'queue');
    }
    this.#pendingShells.push(pending);
    bench?.modelShellQueued(frame.streamId, frame.sequence, this.#pendingShells.length);

    let picture: ShellPicture;
    const decodeStarted = bench ? performance.now() : 0;
    try {
      picture = await this.#decodeShell(frame.shellPng);
    } catch {
      const index = this.#pendingShells.indexOf(pending);
      if (index >= 0) {
        this.#pendingShells.splice(index, 1);
        this.#discardShell(pending, 'decodeError');
        if (this.#pendingShells.some((shell) => shell.picture)) this.#schedulePaint();
      }
      return;
    }
    bench?.modelFrameDecoded(frame.streamId, frame.sequence, performance.now() - decodeStarted);
    if (this.#destroyed || !this.#pendingShells.includes(pending)) {
      closePicture(picture);
      return;
    }

    const isFirst = this.#frame === null;
    pending.picture = picture;
    // Let the host keep rendering while the decoded shells wait for their refreshes.
    onApplied?.(frame);
    if (isFirst) {
      this.#flushPaint();
    } else {
      this.#schedulePaint();
    }
  }

  /**
   * Decodes a shell's PNG in a worker. Where the browser cannot decode this way (no workers, no
   * `DecompressionStream`) its image decoder takes every shell from the first that fails on.
   */
  async #decodeShell(png: Uint8Array<ArrayBuffer>): Promise<ShellPicture> {
    if (this.#decoder === undefined) this.#decoder = ShellDecoder.create();
    const decoder = this.#decoder;
    if (decoder?.usable) {
      try {
        return await decoder.decode(png);
      } catch {
        if (this.#decoder === decoder) {
          decoder.destroy();
          this.#decoder = null;
        }
      }
    }
    return decodePremultipliedPNG(png);
  }

  #discardShell(pending: PendingShell, cause: 'streamReplaced' | 'queue' | 'decodeError' | 'late'): void {
    closePicture(pending.picture);
    pending.picture = null;
    bench?.modelFrameDiscarded(pending.frame.streamId, pending.frame.sequence, cause);
  }

  #schedulePaint(): void {
    if (this.#destroyed || this.#rafId) return;
    if (typeof requestAnimationFrame === 'function') {
      this.#rafId = requestAnimationFrame((refreshMs) => {
        this.#rafId = 0;
        this.#flushPaint(refreshMs);
      });
    } else {
      this.#flushPaint();
    }
  }

  /**
   * Shows the shell due at this refresh, if any, and paints. `videoChanged` is set when a new video
   * picture was uploaded, which needs a paint even when the shell stays.
   */
  #flushPaint(refreshMs?: number, videoChanged = false): void {
    if (this.#destroyed) return;
    // The video and shell callbacks may both run on one refresh: pick the shell once per refresh.
    let pending: PendingShell | undefined;
    if (refreshMs === undefined || refreshMs !== this.#lastShellRefresh) {
      const queue = this.#pendingShells;
      let take: number;
      if (this.#frame === null) {
        // The first shell of all shows as soon as it is decoded.
        take = queue[0]?.picture ? 1 : 0;
      } else {
        take = this.#clock.pick(queue.map((shell) => ({
          presentationUs: shell.frame.presentationUs,
          settled: shell.frame.settled,
          ready: shell.picture !== null,
        })), refreshMs ?? performance.now(), refreshMs !== undefined);
      }
      if (take > 0) {
        const taken = queue.splice(0, take);
        pending = taken.pop();
        for (const late of taken) this.#discardShell(late, 'late');
        this.#lastShellRefresh = refreshMs;
      }
    }
    const picture = pending?.picture;
    if (pending && picture) {
      const { frame } = pending;
      pending.picture = null;
      this.#frame = frame;
      const gl = this.#gl;
      gl.bindTexture(gl.TEXTURE_2D, this.#shellTex);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
      if ('close' in picture) {
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, picture);
        picture.close();
      } else {
        // Already premultiplied, and plain bytes: the upload does not wait on anything.
        gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, picture.width, picture.height, 0,
          gl.RGBA, gl.UNSIGNED_BYTE, picture.pixels);
      }

      if (frame.screen) {
        this.#ensureMask(frame.screen, false);
      }
      if (frame.outgoing) {
        this.#ensureMask(frame.outgoing, true);
      }
    }
    if (picture || videoChanged || refreshMs === undefined) this.paint();
    if (pending && picture) {
      bench?.modelFramePainted(pending.frame.streamId, pending.frame.sequence, refreshMs);
      this.#updateHighlightSVG();
    }
    // Keep looking at each refresh while shells wait or a motion plays, so a queue that runs dry
    // is noticed when it happens.
    if (this.#pendingShells.some((shell) => shell.picture) || this.#clock.anchored) this.#schedulePaint();
  }

  /**
   * Gives the canvas the host's clock as the page reads it, so a motion that starts while the page
   * is busy does not play late throughout (see `ShellClock.hostToPageMs`).
   */
  setHostClock(hostToPageMs: (hostUs: number) => number | undefined): void {
    this.#clock.hostToPageMs = hostToPageMs;
  }

  setHighlight(active: ElementHighlight | null, turns: number): void {
    this.#highlight = active;
    this.#highlightTurns = turns;
    this.#updateHighlightSVG();
  }

  clear(): void {
    if (this.#androidRaf) cancelAnimationFrame(this.#androidRaf);
    this.#androidRaf = 0;
    this.#androidTarget = null;
    if (this.#rafId && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.#rafId);
      this.#rafId = 0;
    }
    this.#frame = null;
    this.#visible = false;
    this.#displaysWithVideo.clear();
    this.#displaysWithPicture.clear();
    this.#videoDisplay = null;
    this.resetStream();
    this.#canvas.hidden = true;
    if (this.#overlay) {
      this.#overlay.setAttribute('hidden', '');
      this.#overlay.replaceChildren();
    }
  }

  destroy(): void {
    this.#destroyed = true;
    this.clear();
    this.#decoder?.destroy();
    this.#decoder = null;
    const gl = this.#gl;
    gl.deleteTexture(this.#videoTextures.cover);
    gl.deleteTexture(this.#videoTextures.inner);
    gl.deleteTexture(this.#shellTex);
    gl.deleteTexture(this.#screenMaskTex);
    gl.deleteTexture(this.#outgoingMaskTex);
    gl.deleteBuffer(this.#vbo);
    gl.deleteBuffer(this.#ibo);
    gl.deleteVertexArray(this.#vao);
    gl.deleteProgram(this.#screenProg);
    gl.deleteProgram(this.#shellProg);
    if (this.#androidProgram) gl.deleteProgram(this.#androidProgram.program);
  }

  paint(): void {
    const frame = this.#frame;
    if (!frame || this.#destroyed) return;
    if (!this.#visible) {
      this.#canvas.hidden = true;
      return;
    }
    const gl = this.#gl;
    const dpr = Math.min(Math.max(globalThis.devicePixelRatio || 1, 1), 3);
    const pxW = Math.max(1, Math.round(frame.viewWidth * dpr));
    const pxH = Math.max(1, Math.round(frame.viewHeight * dpr));
    if (this.#canvas.width !== pxW || this.#canvas.height !== pxH) {
      this.#canvas.width = pxW;
      this.#canvas.height = pxH;
    }
    this.#canvas.style.width = `${frame.viewWidth}px`;
    this.#canvas.style.height = `${frame.viewHeight}px`;
    this.#onPaint?.(frame);
    this.#canvas.hidden = false;

    gl.viewport(0, 0, pxW, pxH);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    gl.bindVertexArray(this.#vao);

    const activeDisplay = frame.activeDisplay;
    if ('shape' in frame) {
      this.#drawAndroid(frame);
      gl.bindVertexArray(null);
      return;
    }
    if (frame.screen) {
      const drawBlack = !this.#displaysWithPicture.has(activeDisplay);
      // While the picture leaving still covers the incoming screen, that screen is not seen.
      bench?.screenPainted(drawBlack && (activeDisplay === 'inner' || !frame.outgoing));
      this.#drawMesh(frame.screen, this.#videoTextures[activeDisplay], this.#screenMaskTex,
        drawBlack, frame.viewWidth, frame.viewHeight);
    }

    const outgoingDisplay: 'cover' | 'inner' = activeDisplay === 'inner' ? 'cover' : 'inner';
    if (frame.outgoing && this.#displaysWithPicture.has(outgoingDisplay)) {
      this.#drawMesh(frame.outgoing, this.#videoTextures[outgoingDisplay], this.#outgoingMaskTex,
        false, frame.viewWidth, frame.viewHeight);
    }

    this.#drawShellQuad(frame);

    gl.bindVertexArray(null);
  }

  #uploadVideoSource(texture: WebGLTexture, source: TexImageSource): void {
    const gl = this.#gl;
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
    gl.generateMipmap(gl.TEXTURE_2D);
  }

  #ensureMask(mesh: FoldableScreenMesh, isOutgoing: boolean): void {
    const key = `${mesh.displayWidth}x${mesh.displayHeight}:${mesh.outline.length}:${mesh.outline[0] ?? ''}`;
    if (isOutgoing) {
      if (this.#outgoingMaskKey === key) return;
      this.#outgoingMaskKey = key;
    } else {
      if (this.#screenMaskKey === key) return;
      this.#screenMaskKey = key;
    }
    const maskCanvas = rasterizeOutlineMask(mesh.outline, mesh.displayWidth, mesh.displayHeight);
    const gl = this.#gl;
    gl.bindTexture(gl.TEXTURE_2D, isOutgoing ? this.#outgoingMaskTex : this.#screenMaskTex);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, maskCanvas);
  }

  #uploadMesh(mesh: FoldableScreenMesh, includeBody = false): number {
    const gl = this.#gl;
    const { vertices, indices } = buildScreenGeometry(mesh, includeBody);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.#vbo);
    gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STREAM_DRAW);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.#ibo);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STREAM_DRAW);
    return indices.length;
  }

  #drawAndroid(frame: AndroidFoldFrame): void {
    const uniforms = this.#androidProgram;
    if (!uniforms || !this.#displaysWithPicture.has(frame.activeDisplay)) return;
    const gl = this.#gl;
    const { shape, screen } = frame;
    const { left, top, right, bottom } = shape.insets;
    const count = this.#uploadMesh(screen, true);
    gl.useProgram(uniforms.program);
    gl.uniform2f(uniforms.viewSize, frame.viewWidth, frame.viewHeight);
    gl.uniform2f(uniforms.size, screen.displayWidth, screen.displayHeight);
    gl.uniform4f(uniforms.insets, left, top, right, bottom);
    gl.uniform4f(uniforms.radii, shape.screenCorners?.[0] ?? shape.screenRadius,
      shape.screenRadius, shape.bodyCorners?.[0] ?? shape.bodyRadius, shape.bodyRadius);
    const hole = (shape.cutout?.width ?? 0) / 2;
    gl.uniform4f(uniforms.details, shape.band, shape.spine ?? 0, hole, (shape.cutout?.top ?? 0) + hole);
    gl.uniform1f(uniforms.bend, Math.sin(frame.tilt));
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.#videoTextures[frame.activeDisplay]);
    gl.uniform1i(uniforms.video, 0);
    gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_SHORT, 0);
  }

  #drawMesh(
    mesh: FoldableScreenMesh,
    videoTex: WebGLTexture,
    maskTex: WebGLTexture,
    drawBlack: boolean,
    viewW: number,
    viewH: number,
  ): void {
    const gl = this.#gl;
    const count = this.#uploadMesh(mesh);
    gl.useProgram(this.#screenProg);
    gl.uniform2f(this.#screenLocs.viewSize, viewW, viewH);
    gl.uniform1f(this.#screenLocs.black, drawBlack ? 1.0 : 0.0);

    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, videoTex);
    gl.uniform1i(this.#screenLocs.video, 0);

    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, maskTex);
    gl.uniform1i(this.#screenLocs.mask, 1);

    gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_SHORT, 0);
  }

  #drawShellQuad(frame: FoldableModelFrame): void {
    const gl = this.#gl;
    const x0 = frame.shellX;
    const y0 = frame.shellY;
    const x1 = x0 + frame.shellWidth;
    const y1 = y0 + frame.shellHeight;
    const v = this.#shellVertices;
    v[0] = x0; v[1] = y0; v[2] = 0; v[3] = 0;
    v[4] = x1; v[5] = y0; v[6] = 1; v[7] = 0;
    v[8] = x1; v[9] = y1; v[10] = 1; v[11] = 1;
    v[12] = x0; v[13] = y1; v[14] = 0; v[15] = 1;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.#vbo);
    gl.bufferData(gl.ARRAY_BUFFER, v, gl.STREAM_DRAW);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.#ibo);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, this.#shellIndices, gl.STREAM_DRAW);

    gl.useProgram(this.#shellProg);
    gl.uniform2f(this.#shellLocs.viewSize, frame.viewWidth, frame.viewHeight);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.#shellTex);
    gl.uniform1i(this.#shellLocs.shell, 0);
    gl.drawElements(gl.TRIANGLES, 6, gl.UNSIGNED_SHORT, 0);
  }

  #updateHighlightSVG(): void {
    const svg = this.#overlay;
    if (!svg) return;
    const frame = this.#frame;
    const active = this.#highlight;
    if (!this.#visible || !frame?.screen || !active?.frame || frame.previewingOpening) {
      svg.setAttribute('hidden', '');
      svg.replaceChildren();
      return;
    }
    const poly = elementPolygon3D(frame.screen, active.frame, active.treeScreen, this.#highlightTurns);
    if (!poly?.length) {
      svg.setAttribute('hidden', '');
      svg.replaceChildren();
      return;
    }
    svg.setAttribute('viewBox', `0 0 ${frame.viewWidth} ${frame.viewHeight}`);
    svg.style.width = `${frame.viewWidth}px`;
    svg.style.height = `${frame.viewHeight}px`;
    const ns = 'http://www.w3.org/2000/svg';
    let polygon = svg.firstElementChild as SVGPolygonElement | null;
    if (!polygon) {
      polygon = document.createElementNS(ns, 'polygon');
      polygon.setAttribute('class', 'foldable-3d-highlight');
      svg.append(polygon);
    }
    polygon.setAttribute('points', poly.map((p) => `${p.x.toFixed(2)},${p.y.toFixed(2)}`).join(' '));
    polygon.dataset.hover = String(Boolean(active.isHover));
    if (active.severity) polygon.dataset.severity = active.severity;
    else delete polygon.dataset.severity;
    svg.removeAttribute('hidden');
  }
}

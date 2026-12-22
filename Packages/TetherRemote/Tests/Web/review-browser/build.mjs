#!/usr/bin/env node
// Opt-in static demo builder for the mounted browser review suite. Creates a brand-new output
// directory exclusively under a safe parent and never empties or overwrites an existing target.

import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
  RESULT_ELEMENT_ID,
  RESULT_MESSAGE_TYPE,
  SCENARIO_NAMES,
  SUITE_NAME,
  assertValidResultsEvidence,
} from './manifest.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, '../../../../..');
const DEFAULT_WEB_DIR = resolve(REPO_ROOT, 'Packages/TetherRemote/Web');
const BOOTSTRAP_ANCHOR = 'createRoot(root).render(<App />);';
const WEB_SRC_PREFIX = '@tether-review-web-src/';
const REQUIRED_PKG = [
  'tether_remote_wasm.js', 'tether_remote_wasm_bg.wasm',
  'tether_h264_wasm.js', 'tether_h264_wasm_bg.wasm',
];
const REQUIRED_WEB = [
  'demo.html', 'vite.config.ts', 'src/main.tsx', 'src/demo/main.tsx',
  'src/demo/client.ts', 'src/demo/screens.ts', 'src/lib/connection.ts', 'src/components/Sessions.tsx',
];

const fail = (message) => { throw new Error(message); };
const isSameOrInside = (a, b) => { const r = relative(b, a); return r === '' || (!r.startsWith('..') && !r.startsWith('/')); };
const canonical = (p) => { try { return realpathSync(p); } catch { return resolve(p); } };

function assertNodeSupported() {
  const [major, minor] = process.versions.node.split('.').map(Number);
  if (major < 22 || (major === 22 && minor < 18)) {
    fail(`Node.js >= 22.18.0 is required (found v${process.versions.node}).`);
  }
}

function validateNewOutDir(outDir, webDir) {
  if (!outDir || !String(outDir).trim()) fail('Missing required output directory (--out <dir>).');
  const resolved = resolve(outDir);
  const parent = dirname(resolved);
  const name = basename(resolved);
  if (!name || parent === resolved) fail(`Refusing invalid output path: ${resolved}`);

  let existing = null;
  try { existing = lstatSync(resolved); } catch (err) {
    if (err?.code !== 'ENOENT' && err?.code !== 'ENOTDIR') throw err;
  }
  if (existing) fail(`Refusing existing or linked output path: ${resolved}`);

  let parentStat;
  try { parentStat = lstatSync(parent); } catch (err) {
    if (err?.code === 'ENOENT') fail(`Parent directory does not exist: ${parent}`);
    throw err;
  }
  let realParent;
  try { realParent = realpathSync(parent); } catch (err) {
    if (err?.code === 'ENOENT') fail(`Refusing broken symlinked parent directory: ${parent}`);
    throw err;
  }
  if (!parentStat.isSymbolicLink() && !parentStat.isDirectory()) fail(`Parent path is not a directory: ${parent}`);
  const parentAllowed =
    realParent === parent || (process.platform === 'darwin' && realParent === `/private${parent}`);
  if (!parentAllowed) fail(`Refusing symlinked parent directory: ${parent}`);
  if (!lstatSync(realParent).isDirectory()) fail(`Parent path is not a directory: ${parent}`);
  if (dirname(realParent) === realParent) fail(`Refusing filesystem root parent: ${realParent}`);

  const realOut = join(realParent, name);
  const protectedDirs = [
    { path: REPO_ROOT, exactOnly: true, label: 'repository root' },
    { path: resolve(REPO_ROOT, 'Packages/TetherRemote/Sources/TetherRemoteHost/Web'), label: 'production Web bundle' },
    { path: resolve(REPO_ROOT, 'build/web-demo'), label: 'regular build/web-demo output' },
    { path: resolve(webDir), label: 'Web source directory' },
    { path: HERE, label: 'review-browser test directory' },
    ...['Packages', 'App', 'Core', 'Scripts', 'Tools', 'docs', '.git'].map((dir) => ({
      path: resolve(REPO_ROOT, dir), label: `repository ${dir} directory`,
    })),
  ];
  for (const { path: target, exactOnly, label } of protectedDirs) {
    const targets = new Set([resolve(target), canonical(target)]);
    for (const candidate of [resolved, realOut]) {
      for (const blocked of targets) {
        const hit = exactOnly
          ? candidate === blocked
          : isSameOrInside(candidate, blocked) || isSameOrInside(blocked, candidate);
        if (hit) fail(`Refusing output path targeting ${label}: ${resolved}`);
      }
    }
  }
  return realOut;
}

function assertPrerequisites(webDir) {
  const resolvedWeb = resolve(webDir);
  if (!existsSync(resolvedWeb) || !lstatSync(resolvedWeb).isDirectory()) fail(`Web directory missing: ${resolvedWeb}`);
  const viteEntry = join(resolvedWeb, 'node_modules/vite/dist/node/index.js');
  if (!existsSync(viteEntry)) fail(`Missing Vite dependency: ${viteEntry}`);
  for (const rel of REQUIRED_WEB) {
    if (!existsSync(join(resolvedWeb, rel))) fail(`Missing Web source file: ${join(resolvedWeb, rel)}`);
  }
  for (const file of REQUIRED_PKG) {
    const full = join(resolvedWeb, 'src/pkg', file);
    if (!existsSync(full)) fail(`Missing Cargo-generated WebAssembly artifact: ${full}`);
  }
  const mainTsx = join(resolvedWeb, 'src/main.tsx');
  if (!readFileSync(mainTsx, 'utf8').includes(BOOTSTRAP_ANCHOR)) {
    fail(`Bootstrap anchor "${BOOTSTRAP_ANCHOR}" not found in ${mainTsx}`);
  }
  for (const file of ['manifest.mjs', 'runner.mjs', 'scenarios.mjs']) {
    if (!existsSync(join(HERE, file))) fail(`Missing test harness file: ${join(HERE, file)}`);
  }
  return { resolvedWeb, viteEntry, mainTsx };
}

function collectStaticFiles(root, dir = root, list = []) {
  for (const name of readdirSync(dir).sort()) {
    const full = join(dir, name);
    const stat = lstatSync(full);
    if (stat.isSymbolicLink()) fail(`Output must not contain symlinks: ${relative(root, full)}`);
    if (stat.isDirectory()) collectStaticFiles(root, full, list);
    else if (stat.isFile()) {
      list.push({
        path: relative(root, full).split('\\').join('/'),
        bytes: stat.size,
        sha256: createHash('sha256').update(readFileSync(full)).digest('hex'),
      });
    }
  }
  return list;
}

export async function buildReviewBrowserDemo({ outDir, webDir = DEFAULT_WEB_DIR, logLevel = 'warn' } = {}) {
  assertNodeSupported();
  const realOut = validateNewOutDir(outDir, webDir);
  const { resolvedWeb, viteEntry, mainTsx } = assertPrerequisites(webDir);

  // Exclusive creation: fails atomically with EEXIST if another process raced to create realOut.
  mkdirSync(realOut);

  const canonicalWeb = realpathSync(resolvedWeb);
  const canonicalMain = realpathSync(mainTsx);
  const runnerPath = realpathSync(join(HERE, 'runner.mjs'));
  let injected = false;

  const { build } = await import(pathToFileURL(viteEntry).href);
  await build({
    root: canonicalWeb,
    configFile: join(canonicalWeb, 'vite.config.ts'),
    mode: 'demo',
    logLevel,
    build: { outDir: realOut, emptyOutDir: false },
    plugins: [{
      name: 'tether-review-browser-tests',
      enforce: 'pre',
      resolveId(id) {
        return id.startsWith(WEB_SRC_PREFIX) ? join(canonicalWeb, 'src', id.slice(WEB_SRC_PREFIX.length)) : null;
      },
      transform(source, id) {
        const cleanId = id.split('?')[0];
        if (cleanId !== canonicalMain && cleanId !== resolve(mainTsx)) return null;
        if (!source.includes(BOOTSTRAP_ANCHOR)) fail(`Bootstrap anchor missing in ${cleanId}`);
        injected = true;
        return `import { bootstrapReviewBrowserTests } from ${JSON.stringify(runnerPath)};\n`
          + source.replace(BOOTSTRAP_ANCHOR, `if (!bootstrapReviewBrowserTests()) {\n  ${BOOTSTRAP_ANCHOR}\n}`);
      },
    }],
  });

  if (!injected) fail('Vite completed without injecting the review-browser bootstrap.');
  const indexPath = join(realOut, 'index.html');
  if (!existsSync(indexPath) || lstatSync(indexPath).isSymbolicLink() || lstatSync(indexPath).size === 0) {
    fail(`Missing built entry point: ${indexPath}`);
  }

  const assets = collectStaticFiles(realOut);
  const jsFiles = assets.filter((f) => f.path.startsWith('assets/') && f.path.endsWith('.js'));
  const cssFiles = assets.filter((f) => f.path.startsWith('assets/') && f.path.endsWith('.css'));
  if (!jsFiles.length || !cssFiles.length) fail(`Missing expected assets (${jsFiles.length} js, ${cssFiles.length} css).`);
  const hasMarkers = jsFiles.some((f) => {
    const js = readFileSync(join(realOut, f.path), 'utf8');
    return js.includes(RESULT_ELEMENT_ID) && js.includes(RESULT_MESSAGE_TYPE);
  });
  if (!hasMarkers) fail('Built JavaScript bundle is missing runner markers.');

  const manifest = {
    suite: SUITE_NAME,
    mode: 'demo-mounted-tests',
    entry: 'index.html',
    resultElementId: RESULT_ELEMENT_ID,
    caseCount: SCENARIO_NAMES.length,
    expectedCases: [...SCENARIO_NAMES],
    urls: { all: './?case=all', singleTemplate: './?case=<name>' },
    assets,
  };
  writeFileSync(join(realOut, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`, 'utf8');
  return { ok: true, outDir: realOut, caseCount: SCENARIO_NAMES.length, assetCount: assets.length };
}

function parseArgs(argv) {
  let outDir = null;
  let webDir = DEFAULT_WEB_DIR;
  let verifyPath = null;
  let quiet = false;
  const nextValue = (flag, i) => {
    const val = argv[i + 1];
    if (!val || val.startsWith('-')) fail(`Missing value for ${flag}`);
    return val;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '-h' || arg === '--help') return { help: true };
    if (arg === '--out' || arg === '-o') { outDir = nextValue(arg, i); i += 1; }
    else if (arg === '--web-dir') { webDir = nextValue(arg, i); i += 1; }
    else if (arg === '--verify-results') { verifyPath = nextValue(arg, i); i += 1; }
    else if (arg === '--quiet') quiet = true;
    else if (arg.startsWith('-')) fail(`Unknown flag: ${arg}`);
    else if (!outDir) outDir = arg;
    else fail(`Unexpected extra argument: ${arg}`);
  }
  if (verifyPath !== null && outDir !== null) fail('Cannot combine --verify-results with --out.');
  return { help: false, outDir, webDir, verifyPath, quiet };
}

function verifyResultsFile(filePath) {
  const resolved = resolve(filePath);
  if (!existsSync(resolved) || !lstatSync(resolved).isFile()) fail(`Missing results evidence file: ${resolved}`);
  let parsed;
  try { parsed = JSON.parse(readFileSync(resolved, 'utf8')); } catch (err) {
    fail(`Invalid JSON in results evidence ${resolved}: ${err instanceof Error ? err.message : String(err)}`);
  }
  return assertValidResultsEvidence(parsed, SCENARIO_NAMES);
}

const USAGE = [
  'Usage:',
  '  node Packages/TetherRemote/Tests/Web/review-browser/build.mjs --out <new-dir> [--web-dir <dir>] [--quiet]',
  '  node Packages/TetherRemote/Tests/Web/review-browser/build.mjs --verify-results <results.json>',
].join('\n');

const isMain = process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
if (isMain) {
  try {
    const args = parseArgs(process.argv.slice(2));
    if (args.help) { console.log(USAGE); process.exit(0); }
    if (args.verifyPath !== null) {
      const verified = verifyResultsFile(args.verifyPath);
      console.log(JSON.stringify({ ok: true, mode: verified.mode, verified: true }, null, 2));
      process.exit(0);
    }
    console.log(JSON.stringify(await buildReviewBrowserDemo({
      outDir: args.outDir, webDir: args.webDir, logLevel: args.quiet ? 'silent' : 'warn',
    }), null, 2));
  } catch (err) {
    console.error(`review-browser build failed: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}

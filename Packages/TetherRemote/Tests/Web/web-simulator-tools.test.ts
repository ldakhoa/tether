import assert from 'node:assert/strict';
import test from 'node:test';
import { acceptsMedia, classifyDrop, uploadMedia } from '../../Web/src/lib/mediaUpload.ts';
import {
  CA_DEBUG_OPTIONS, debugOptions, filterWebConsole, keepDebugOptions, parseCameraFeed,
  parsePermissions, parseWebElementFrame, parseWebViews, rememberDebugOption,
} from '../../Web/src/lib/simulatorTools.ts';
import { availableTabs } from '../../Web/src/lib/tools.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const reply = (value: unknown): RemoteResult => ({
  type: 'tool', text: JSON.stringify(value), isError: false, truncated: false,
});

test('Web Views is offered only with the page listing tool', () => {
  assert.deepEqual(availableTabs([{ name: 'list_webviews' }]), ['webviews']);
  assert.deepEqual(availableTabs([{ name: 'get_webview_html' }, { name: 'evaluate_webview_js' }]), []);
});

test('WebKit reports parse page IDs, console levels and device-space element frames', () => {
  assert.deepEqual(parseWebViews([
    '1 inspectable web view on Fake iPhone.',
    'Safari (com.apple.mobilesafari), frontmost:',
    '- PID:9/1: page "Web Fixture" https://example.org',
    '- did not list its pages in time; list again',
  ].join('\n')), [{ id: 'PID:9/1', label: 'page "Web Fixture" https://example.org' }]);
  assert.deepEqual(parseWebViews('No inspectable web views.'), []);
  assert.equal(filterWebConsole('3 messages:\n[log] loaded\n[error] failed\nmore details\n[warning] slow', 'error'), '[error] failed\nmore details');
  assert.deepEqual(parseWebElementFrame('rect in the page (CSS pixels): x 1, y 2, width 10, height 20\nelement on the screen (points): x -2.5, y 110, width 40, height 20'), {
    x: -2.5, y: 110, width: 40, height: 20,
  });
  assert.equal(parseWebElementFrame('rect in the page (CSS pixels): x 1, y 2, width 10, height 20'), null);
});

test('camera state and Core Animation controls use the host keys', () => {
  assert.deepEqual(parseCameraFeed(reply({ source: 'placeholder', mirror: 'auto', is_placeholder: true })), {
    source: 'placeholder', mirror: 'auto',
  });
  assert.deepEqual(parseCameraFeed(reply({ source: 'mac_camera', mirror: 'on' })), { source: 'mac_camera', mirror: 'on' });
  assert.throws(() => parseCameraFeed(reply({ source: 'off', mirror: 'invalid' })), /invalid camera state/);
  assert.deepEqual(CA_DEBUG_OPTIONS.map(([key]) => key), [
    'color_blended', 'color_copies', 'color_misaligned', 'color_offscreen', 'slow_animations',
  ]);
});

test('debug switches remember each running simulator separately and reset after shutdown', () => {
  rememberDebugOption('one', 'color_blended', true);
  rememberDebugOption('one', 'color_offscreen', true);
  rememberDebugOption('two', 'color_misaligned', true);
  rememberDebugOption('one', 'color_blended', false);
  assert.deepEqual(debugOptions('one'), { color_blended: false, color_offscreen: true });
  keepDebugOptions(new Set(['two']));
  assert.deepEqual(debugOptions('one'), {});
  assert.deepEqual(debugOptions('two'), { color_misaligned: true });
  keepDebugOptions(new Set());
});

test('recorded permissions use the simulator snapshot shape', () => {
  const permission = { bundle_id: 'com.example.app', service: 'photos-limited', authorization: 'limited' };
  assert.deepEqual(availableTabs([{ name: 'list_app_permissions' }]), ['actions']);
  assert.deepEqual(parsePermissions(reply({ entries: [permission, null, { service: 'camera' }] })), [permission]);
  assert.deepEqual(parsePermissions(reply({ entries: [] })), []);
});

test('classifies media, app bundles and unsupported files by extension', () => {
  assert.deepEqual(classifyDrop('sample.PNG'), { kind: 'media', fileExtension: 'png' });
  assert.deepEqual(classifyDrop('sample.mov'), { kind: 'media', fileExtension: 'mov' });
  for (const file of ['Sample.app', 'Sample.APP/', 'Sample.ipa', 'Sample.apk']) {
    assert.deepEqual(classifyDrop(file), { kind: 'app' });
  }
  assert.deepEqual(classifyDrop('sample.png.zip'), { kind: 'unsupported' });
});

test('uploads ordered binary chunks and reports progress after acknowledgment', async () => {
  const messages: Array<Record<string, unknown>> = [];
  const progress: number[] = [];
  const file = new File([new Uint8Array(300_000).fill(255)], 'sample.png');
  await uploadMedia({
    async request(build) {
      messages.push(build(messages.length + 1) as Record<string, unknown>);
      return { type: 'done' };
    },
  }, 'simulator', file, 'png', (percent) => progress.push(percent), new AbortController().signal);
  assert.deepEqual(messages.map(({ type, requestId, offset, totalBytes, data }) => [
    type, requestId, offset, totalBytes, (data as Uint8Array).length, (data as Uint8Array)[0],
  ]), [
    ['mediaUploadChunk', 1, 0, 300_000, 262_144, 255],
    ['mediaUploadChunk', 2, 262_144, 300_000, 37_856, 255],
  ]);
  assert.deepEqual(progress, [87, 100]);
});

test('photos and videos drop on iPhone and iPad simulators and Android emulators only', () => {
  assert.equal(acceptsMedia({ kind: 'simulator', platform: 'ios' }), true);
  assert.equal(acceptsMedia({ kind: 'simulator', platform: 'ipadOs' }), true);
  assert.equal(acceptsMedia({ kind: 'emulator', platform: 'android' }), true);
  assert.equal(acceptsMedia({ kind: 'simulator', platform: 'watchOs' }), false);
  assert.equal(acceptsMedia({ kind: 'physical', platform: 'android' }), false);
  assert.equal(acceptsMedia({ kind: 'physical', platform: 'ios' }), false);
});

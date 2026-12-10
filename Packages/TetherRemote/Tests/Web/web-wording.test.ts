// The page's own wording for tool answers written for agents.
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-wording.test.ts

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { forPeople } from '../../Web/src/lib/wording.ts';

const TOOLS = new URL('../../../../Core/crates/tether-core/src/tools/', import.meta.url);

/** A tool name or an argument as only an agent would use it. */
const AGENT_WORDS = /\b(?:[a-z]+_[a-z_]+)\b|\bI left\b|\bwith tap\b/;

/**
 * One answer per rule: the Rust file it comes from, a piece of that file's text (so that a reworded
 * answer there fails this test instead of silently reaching the page), the answer and the page's.
 */
const ANSWERS: Array<[file: string, source: string, answer: string, shown: string]> = [
  ['navigation.rs', 'it has no key that only closes it',
    'The keyboard is showing, but it has no key that only closes it: its action key is "search", which would submit the field or move on. I left it alone. Tap that key with tap if submitting is what you want, or tap an empty part of the screen outside the field.',
    'The keyboard stays up: its “search” key would submit the field or move on. Tap an empty part of the screen to close it.'],
  ['navigation.rs', 'the tree shows no key that closes it',
    'The keyboard is showing, but the tree shows no key that closes it. Tap an empty part of the screen outside the field, or press its action key.',
    'The keyboard has no key that closes it. Tap an empty part of the screen outside the field.'],
  ['navigation.rs', 'hide_keyboard cannot tell whether',
    'hide_keyboard cannot tell whether Test iPhone shows a keyboard, or close one.',
    'Tether cannot tell whether Test iPhone shows a keyboard, or close one.'],
  ['navigation.rs', 'hide_keyboard needs the UI tree',
    'hide_keyboard needs the UI tree to find the keyboard, and Test iPhone cannot give one.',
    'Tether cannot find the keyboard: Test iPhone does not describe what is on its screen.'],
  ['exec.rs', 'call wait_for with an element you expect',
    'Launched com.example.Notes. The app had not drawn its first screen yet after 5 s: call wait_for with an element you expect to wait for it.',
    'Launched com.example.Notes. The app had not drawn its first screen yet after 5 s.'],
  ['exec.rs', 'Narrow with process, subsystem, text, level or a smaller last_seconds to see them',
    '… 12 older lines left out (at most 200 lines and 64 KB are returned). Narrow with process, subsystem, text, level or a smaller last_seconds to see them.',
    '… 12 older lines left out (at most 200 lines and 64 KB are returned). Narrow the filters to see them.'],
  ['exec.rs', 'Raise limit (up to 1000) or narrow with',
    '… Showing the newest 200 lines, the limit; older ones may exist. Raise limit (up to 1000) or narrow with process, subsystem, text, level or a smaller last_seconds.',
    '… Showing the newest 200 lines, the limit; older ones may exist. Narrow the filters to see them.'],
  ['camera.rs', 'launch an app with bundle_id to give it the camera',
    'The camera of Test iPhone is off. Apps already launched with the camera see the change at once; launch an app with bundle_id to give it the camera.',
    'The camera of Test iPhone is off. Apps already launched with the camera see the change at once; give an app the camera from Tether on the Mac.'],
  ['app_actions.rs', 'name the app: give',
    'send_push_notification: name the app: give "bundle_id", or put its bundle id in the payload under "Simulator Target Bundle".',
    'Choose an app, or put its bundle ID in the payload under “Simulator Target Bundle”.'],
  ['simulators.rs', 'shutdown_device it first. Nothing was changed.',
    'Test Pixel is not shut down, so it cannot be duplicated; shutdown_device it first. Nothing was changed.',
    'Test Pixel is not shut down, so it cannot be duplicated; shut it down first. Nothing was changed.'],
  ['webview.rs', 'so use evaluate_webview_js to trigger',
    'Notes on Test iPhone has logged nothing. A page replays only a limited number of earlier messages when Tether attaches, so use evaluate_webview_js to trigger the behaviour again, then read the console.',
    'Notes on Test iPhone has logged nothing. A page replays only a limited number of earlier messages when Tether attaches, so repeat what you did in the app, then read the console again.'],
  ['webview.rs', 'older not shown; pass a larger limit',
    'The newest 100 of 130 console messages, oldest first (30 older not shown; pass a larger limit):',
    'The newest 100 of 130 console messages, oldest first (30 older not shown):'],
  ['webview.rs', 'Call list_webviews to see why',
    'No inspectable page on Test iPhone matches "1": the device lists no web views now. Call list_webviews to see why.',
    'No inspectable page on Test iPhone matches "1": the device lists no web views now.'],
  ['webview.rs', 'Call list_webviews to see what is open now',
    'The page on Test iPhone closed while Tether was attached to it. Call list_webviews to see what is open now.',
    'The page on Test iPhone closed while Tether was attached to it. Refresh the web views to see what is open now.'],
  ['webview.rs', "then call list_webviews, as the page's id changes",
    "Reloading the page usually brings it back; then call list_webviews, as the page's id changes.",
    'Reloading the page usually brings it back; then refresh the web views.'],
  ['webview.rs', 'Scroll it into view with scroll (or evaluate_webview_js with scrollIntoView)',
    'there is no point to tap. Scroll it into view with scroll (or evaluate_webview_js with scrollIntoView) and inspect it again.',
    'there is no point to tap. Scroll it into view and inspect it again.'],
  ['webview.rs', '(describe_ui shows what is on screen)',
    "the web view's frame was not found in the accessibility tree (describe_ui shows what is on screen).",
    "the web view's frame was not found in the accessibility tree."],
  ['webview.rs', 'read the markup with get_webview_html',
    'No element matches "#a" in the page. The selector may be wrong: read the markup with get_webview_html, or check with evaluate_webview_js and document.querySelectorAll.',
    'No element matches "#a" in the page. The selector may be wrong: check it against the page\'s HTML.'],
  ['network.rs', 'so call network_start first',
    "Network capture is off on Test iPhone. Conditions apply to traffic through Tether's proxy, so call network_start first.",
    "Network capture is off on Test iPhone. Conditions apply to traffic through Tether's proxy, so start capture first."],
];

test('a tool answer written for an agent is put in the page’s own words', () => {
  for (const [file, source, answer, shown] of ANSWERS) {
    assert.ok(readFileSync(new URL(file, TOOLS), 'utf8').includes(source), `${file} no longer says: ${source}`);
    assert.equal(forPeople(answer), shown);
    assert.doesNotMatch(forPeople(answer), AGENT_WORDS);
  }
});

test('a refusal loses the tool’s name at its start, and other text is left alone', () => {
  assert.equal(forPeople('set_device_setting: that setting needs a booted device.'),
    'That setting needs a booted device.');
  for (const text of ['Sent a push notification.', 'Test iPhone: not booted.',
    'No such file: my_notes.txt', 'Granted photos to com.example.Notes on Test iPhone.']) {
    assert.equal(forPeople(text), text);
  }
});

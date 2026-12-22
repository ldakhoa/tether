import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { deviceTools } from '../../Web/src/lib/deviceTools.ts';
import { SHORTCUTS } from '../../Web/src/lib/shortcuts.ts';
import type { SpeakerControl } from '../../Web/src/lib/sound.ts';

const sound: SpeakerControl = {
  state: 'off', label: 'Turn Sound On', description: 'Sound is off.', icon: 'speaker-off', pressed: false, unavailable: null,
};

function fixture() {
  const calls: string[] = [];
  return {
    calls,
    tools: {
      connected: true,
      live: true,
      held: null,
      reviewing: false,
      openURL: () => calls.push('url'),
      speaker: { control: sound, onClick: () => calls.push('sound') },
      shareMicrophone: () => calls.push('mic'),
      review: () => calls.push('review'),
    },
  };
}

test('the menu preserves the URL shortcut, local audio and review without acting on render', () => {
  const { tools, calls } = fixture();
  const actions = deviceTools(tools);
  assert.deepEqual(actions.map((a) => a.label), [
    'Open URL…', 'Turn Sound On', 'Share Microphone with Device', 'Review Screen',
  ]);
  assert.equal(actions[0].shortcut, SHORTCUTS.openURL.symbols);
  assert.equal(actions[0].keyShortcuts, 'Meta+Control+U');
  assert.equal(actions[1].reason, sound.description);
  assert.deepEqual(calls, []);
  for (const action of actions) action.onClick();
  assert.deepEqual(calls, ['url', 'sound', 'mic', 'review']);
});

test('the sound menu item keeps its identity as the stream starts playing', () => {
  const { tools } = fixture();
  const starting: SpeakerControl = { ...sound, state: 'starting', icon: 'speaker-waiting', label: 'Turn Sound Off' };
  const playing: SpeakerControl = { ...starting, state: 'on', icon: 'speaker' };
  for (const control of [sound, starting, playing]) {
    const actions = deviceTools({ ...tools, speaker: { ...tools.speaker, control } });
    assert.equal(actions.find((item) => item.id === 'sound')?.icon, control.icon);
  }
});

test('the menu omits capabilities absent from this device', () => {
  const { tools } = fixture();
  assert.deepEqual(deviceTools({
    ...tools, openURL: undefined, review: undefined, shareMicrophone: undefined,
    speaker: { ...tools.speaker, control: null },
  }), []);
});

test('losing control prevents URL, review and microphone actions, but still allows leaving review', () => {
  const { tools } = fixture();
  for (const state of [{ held: 'In use by another person' }, { connected: false }]) {
    const actions = deviceTools({ ...tools, ...state });
    assert.deepEqual(actions.map((a) => a.icon), ['link', 'speaker-off', 'review']);
    assert.equal(actions[0].disabled, true);
    assert.equal(actions[2].disabled, true);
    assert.equal(actions[0].reason, state.held);
    const exit = deviceTools({ ...tools, ...state, reviewing: true }).find((a) => a.label === 'Exit Review');
    assert.ok(exit && !exit.disabled);
  }
  assert.equal(deviceTools({ ...tools, live: false }).find((a) => a.icon === 'review')?.disabled, true);
});

test('More Actions is the only group of these commands, with no extra toolbar or side rail', () => {
  const source = (file: string) => readFileSync(new URL('../../Web/src/' + file, import.meta.url), 'utf8');
  const toolbar = source('components/Toolbar.tsx');
  assert.match(source('components/Titlebar.tsx'), /id="button-more-actions"[\s\S]*?menuTools\.map\(/);
  assert.doesNotMatch(toolbar, /device-utilities|button-(open-url|sound|review)|data-docked/);
  assert.doesNotMatch(source('style.css'), /device-utilities|data-docked/);
  assert.match(toolbar, /microphoneStatus !== 'off'[\s\S]*?pageMicrophone\.stop\(\)/);
  assert.doesNotMatch(toolbar, /pageMicrophone\.toggle/);
});

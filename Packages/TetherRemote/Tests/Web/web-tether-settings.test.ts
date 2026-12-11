import assert from 'node:assert/strict';
import test from 'node:test';
import {
  canChangeHostSettings,
  choiceLabel,
  parseHostSettings,
  setSettingArguments,
  settingsInPane,
  withSetting,
} from '../../Web/src/lib/tetherSettings.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const reply = (value: unknown): RemoteResult => ({
  type: 'tool', text: JSON.stringify(value), isError: false, truncated: false,
});

const SLIM = {
  key: 'slim_simulators', title: 'Slim Simulators', pane: 'Simulators', value: true,
  accepts: 'true or false', line: 'Start simulators without optional background services.',
};
const FORMAT = {
  key: 'recording_format', title: 'Recording Format', pane: 'Capture', value: 'mp4',
  choices: ['mp4', 'mov'], accepts: 'mp4 or mov', line: 'The movie format recordings are saved in.',
};

test('the host’s settings are read with their pane, value and choices', () => {
  const settings = parseHostSettings(reply({ settings: [SLIM, FORMAT], only_the_person_changes: ['mcp_server'] }));
  assert.deepEqual(settings, [
    { key: 'slim_simulators', title: 'Slim Simulators', pane: 'Simulators', line: SLIM.line, value: true },
    {
      key: 'recording_format', title: 'Recording Format', pane: 'Capture', line: FORMAT.line,
      value: 'mp4', choices: ['mp4', 'mov'],
    },
  ]);
  assert.deepEqual(settingsInPane(settings, 'Capture').map((setting) => setting.key), ['recording_format']);
  assert.deepEqual(settingsInPane(settings, 'Agents'), []);
});

test('settings about the Mac app’s own windows are left out', () => {
  const settings = parseHostSettings(reply({
    settings: [
      { key: 'appearance', title: 'Appearance', pane: 'Appearance', value: 'dark', choices: ['system', 'light', 'dark'] },
      { key: 'show_device_frame', title: 'Show Device Frame', pane: 'General', value: true },
      { key: 'show_in_menu_bar', title: 'Show Tether in the Menu Bar', pane: 'General', value: false },
      SLIM,
    ],
  }));
  assert.deepEqual(settings.map((setting) => setting.key), ['slim_simulators']);
});

test('entries the page cannot draw are dropped, and a reply without a list is an error', () => {
  const settings = parseHostSettings(reply({
    settings: [
      null,
      { key: 'no_title', pane: 'General', value: true },
      { key: 'no_pane', title: 'No Pane', value: true },
      { key: 'number', title: 'Number', pane: 'General', value: 3 },
      { key: 'choice_without_choices', title: 'Choice', pane: 'General', value: 'a' },
      { key: 'value_not_offered', title: 'Choice', pane: 'General', value: 'c', choices: ['a', 'b'] },
      SLIM,
    ],
  }));
  assert.deepEqual(settings.map((setting) => setting.key), ['slim_simulators']);
  assert.throws(() => parseHostSettings(reply({ settings: 'none' })), /invalid list of settings/);
});

test('a host offers its settings when it lists both tools', () => {
  assert.equal(canChangeHostSettings(new Set(['get_tether_settings', 'set_tether_setting'])), true);
  assert.equal(canChangeHostSettings(new Set(['get_tether_settings'])), false);
  assert.equal(canChangeHostSettings(new Set()), false);
});

test('a change names the key and the new value, and shows before the host answers', () => {
  assert.deepEqual(setSettingArguments('slim_simulators', false), { key: 'slim_simulators', value: false });
  assert.deepEqual(setSettingArguments('recording_format', 'mov'), { key: 'recording_format', value: 'mov' });
  const settings = parseHostSettings(reply({ settings: [SLIM, FORMAT] }));
  const changed = withSetting(settings, 'recording_format', 'mov');
  assert.equal(changed[1]?.value, 'mov');
  assert.equal(changed[0]?.value, true);
  assert.equal(settings[1]?.value, 'mp4');
});

test('choices read as a control shows them', () => {
  assert.equal(choiceLabel('mp4'), 'MPEG-4');
  assert.equal(choiceLabel('mov'), 'QuickTime');
  assert.equal(choiceLabel('system'), 'System');
  assert.equal(choiceLabel('half_open'), 'Half open');
});

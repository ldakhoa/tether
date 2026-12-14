import assert from 'node:assert/strict';
import { test } from 'node:test';
import { inspectorFocus, restoreInspectorFocus } from '../../Web/src/lib/inspectorFocus.ts';

function fixture() {
  const targets = new Map<string, unknown>();
  const page = {
    activeElement: null as unknown,
    body: {},
    querySelector: (selector: string) => targets.get(selector),
  };
  function control(selector: string, inside = false) {
    const node = {
      isConnected: true, disabled: false, hidden: false, visible: true,
      closest: (query: string) => (query === '#tools' ? inside : node.hidden) ? node : null,
      matches: (query: string) => query === ':disabled' && node.disabled,
      getClientRects: () => node.visible ? [{}] : [],
      focus(options?: FocusOptions) {
        assert.equal(options?.preventScroll, true);
        page.activeElement = node;
      },
    };
    targets.set(selector, node);
    return node;
  }
  const logs = control('#logs-list', true);
  const tab = control('#tools [role="tab"][aria-selected="true"]', true);
  const toggle = control('#button-tools');
  const more = control('#button-more-actions');
  const stage = control('#stage');
  const document = page as unknown as Document;
  page.activeElement = logs;
  const before = inspectorFocus(document);
  return { page, document, logs, tab, toggle, more, stage, targets, restore: () => restoreInspectorFocus(document, before) };
}

test('failed launch, release or log process replacement returns lost focus to the selected inspector tab', () => {
  for (const change of [{ disabled: true }, { isConnected: false }, { hidden: true }]) {
    for (const blurred of [true, false]) {
      const { page, logs, tab, restore } = fixture();
      Object.assign(logs, change);
      if (blurred) page.activeElement = page.body;
      restore();
      assert.equal(page.activeElement, tab);
    }
  }
});

test('a closed inspector prefers its toggle, then a visible toolbar action or the stage', () => {
  const { page, logs, tab, toggle, more, stage, restore } = fixture();
  logs.hidden = tab.hidden = true;
  restore();
  assert.equal(page.activeElement, toggle);
  page.activeElement = page.body;
  toggle.disabled = true;
  restore();
  assert.equal(page.activeElement, more);
  page.activeElement = page.body;
  more.visible = false;
  restore();
  assert.equal(page.activeElement, stage);
});

test('updates never take focus from a surviving control, an outside target or a modal', () => {
  const { page, document, logs, stage, targets, restore } = fixture();
  restore();
  assert.equal(page.activeElement, logs);
  page.activeElement = page.body;
  restore();
  assert.equal(page.activeElement, page.body);
  logs.isConnected = false;
  page.activeElement = stage;
  assert.equal(inspectorFocus(document), null);
  restore();
  assert.equal(page.activeElement, stage);
  page.activeElement = page.body;
  targets.set('dialog[open], [aria-modal="true"]', {});
  restore();
  assert.equal(page.activeElement, page.body);
});

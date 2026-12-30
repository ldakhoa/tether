import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  displaySearch, layoutFor, reloadSearch, reviewDocument, type Sheet, type Source,
} from '../../Web/src/preview/preview.ts';

const stage = { width: 900, height: 740 };

test('the Swift viewer owns the whole stage and keeps its viewport at manual zoom', () => {
  const fit = layoutFor(stage, null, false, true, null, null);
  assert.deepEqual(fit.viewport, stage);
  assert.deepEqual(fit.layout!.screen, { x: 0, y: 0, ...stage });
  assert.equal(fit.layout!.cutout, null);
  const zoom = layoutFor(stage, null, false, true, 0.8, stage);
  assert.deepEqual(zoom.viewport, stage);
  assert.deepEqual(zoom.layout!.screen, { x: 90, y: 74, width: 720, height: 592 });
  const narrow = { width: 390, height: 680 };
  assert.deepEqual(layoutFor(narrow, null, false, false, null, null).viewport, narrow);
  assert.equal(layoutFor({ width: 0, height: 0 }, null, false, false, null, null).layout, null);
});

test('standalone apps get the same framed phone and tablet geometry in both orientations', () => {
  for (const device of ['phone', 'tablet'] as const) {
    for (const landscape of [false, true]) {
      const { viewport, layout } = layoutFor(stage, device, landscape, true, null, null);
      assert.equal(viewport.width > viewport.height, landscape);
      assert.ok(layout && layout.body.width <= stage.width && layout.body.height <= stage.height);
      assert.equal(layout.screen.width, viewport.width * layout.scale);
      assert.equal(layout.screen.height, viewport.height * layout.scale);
      assert.equal(!!layout.cutout, device === 'phone');
      const bare = layoutFor(stage, device, landscape, false, 1, null);
      assert.equal(bare.layout!.cutout, null);
      assert.equal(bare.layout!.screen.width, viewport.width);
      assert.deepEqual(bare.viewport, viewport);
    }
  }
});

test('only the active sandbox can request a reload with bounded display hints', () => {
  const viewer = {} as Window;
  const layout = '?zoom=fit&device=tablet&fold=flat&orientation=landscape&url=ignored';
  const data = { type: 'swift-preview:device', reload: true, layout };
  const event = { source: viewer, origin: 'null', data };
  assert.equal(reloadSearch(event, viewer, true), '?device=tablet&orientation=landscape&fold=flat&zoom=fit');
  assert.equal(reloadSearch(event, null, true), null);
  assert.equal(reloadSearch(event, {} as Window, true), null);
  assert.equal(reloadSearch(event, viewer, false), null);
  assert.equal(reloadSearch({ ...event, origin: 'https://example.com' }, viewer, true), null);
  for (const invalid of [null, {}, { ...data, type: 'another' }, { ...data, reload: 1 },
    { ...data, layout: 'x'.repeat(257) }, { ...data, layout: {} }]) {
    assert.equal(reloadSearch({ ...event, data: invalid }, viewer, true), null);
  }
  assert.equal(displaySearch('?device=a%2Fb&zoom=1.5&fold=not+valid&orientation=' + 'x'.repeat(49)), '?zoom=1.5');
  assert.equal(displaySearch('?build=wrong&port=1234'), '');
});

test('reviews carry the build and each region’s viewport without the write token', () => {
  const source: Source = { kind: 'swift', name: 'Tally', build: 'a'.repeat(64), reviewToken: 'private' };
  const sheet: Sheet = {
    layout: 'SwiftUI viewer', viewport: stage,
    notes: [{ id: 'one', kind: 'change', number: 1, linkedNotes: [], elements: [], text: 'Undo the last move',
      shapes: [{ kind: 'rect', frame: { x: 8, y: 24, width: 48, height: 44 }, color: '#ff3b30' }] }],
  };
  const tablet = { width: 1024, height: 768 };
  const report = reviewDocument(source, [sheet, { ...sheet, viewport: tablet }]);
  assert.equal(report.build, source.build);
  assert.deepEqual(report.notes.map(note => note.viewport), [stage, tablet]);
  assert.deepEqual(report.notes[0].shapes, sheet.notes[0].shapes);
  assert.equal(JSON.stringify(report).includes('private'), false);
});

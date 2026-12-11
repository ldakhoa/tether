// Checks the logic behind the browser page's Agent tab and MCP pill (Web/src/lib/agents.ts) under
// Node: following the host's `agents` messages, clearing the list in this browser only, the
// wording the Mac uses, and asking for the activity only from a host that sends it.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import * as agents from '../../Web/src/lib/agents.ts';
import type { AgentActivity, AgentsEvent } from '../../Web/src/lib/agents.ts';

const START = 1_765_000_000_000;

function call(id: string, overrides: Partial<AgentActivity> = {}): AgentActivity {
  return {
    id, tool: 'tap', summary: 'Tap “Sign In” at (196, 540)', deviceId: 'A',
    startedAtMs: START + Number(id) * 1000, finishedAtMs: START + Number(id) * 1000 + 42,
    outcome: 'succeeded', byThisClient: false, ...overrides,
  };
}

function message(overrides: Partial<AgentsEvent> = {}): AgentsEvent {
  return {
    type: 'agents',
    server: { status: 'running', agents: 1, address: '~/Library/Application Support/Tether/mcp.sock' },
    driving: [],
    replaces: false,
    activity: [],
    setup: [],
    ...overrides,
  };
}

const SETUP = [{ client: 'Claude Code', snippet: 'claude mcp add --scope user tether -- "/Applications/Tether.app/Contents/MacOS/tether-mcp"', hint: 'Run it in Terminal.' }];

function withStorage(run: (store: Map<string, string>) => void) {
  const store = new Map<string, string>();
  const saved = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', {
    value: {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => { store.set(key, value); },
    },
    configurable: true,
    writable: true,
  });
  try {
    run(store);
  } finally {
    if (saved) Object.defineProperty(globalThis, 'localStorage', saved);
    else delete (globalThis as Record<string, unknown>).localStorage;
  }
}

/** A connection that records what the store sends and lets a test play the host. */
class FakeConnection {
  protocolVersion = 0;
  sent: unknown[] = [];
  #listeners = new Map<string, ((detail: unknown) => void)[]>();

  on(type: string, listener: (detail: unknown) => void) {
    const list = this.#listeners.get(type) ?? [];
    list.push(listener);
    this.#listeners.set(type, list);
    return () => list.splice(list.indexOf(listener), 1);
  }

  send(message: unknown) {
    this.sent.push(message);
    return true;
  }

  emit(type: string, detail: unknown) {
    for (const listener of this.#listeners.get(type) ?? []) listener(detail);
  }

  establish(version: number, hostId = 'host-1') {
    this.protocolVersion = version;
    this.emit('established', { type: 'established', version, hostId, hostName: 'Test Mac' });
  }
}

test('the first message replaces the list and later ones add or update a call in place', () => {
  let state = agents.applyAgents(agents.NO_AGENTS, message({
    replaces: true, activity: [call('2'), call('1')], setup: SETUP, driving: ['A'],
  }));
  assert.equal(state.available, true);
  assert.deepEqual(state.entries.map((entry) => entry.id), ['2', '1']);
  assert.deepEqual(state.driving, ['A']);

  state = agents.applyAgents(state, message({ activity: [call('3', { outcome: 'running', finishedAtMs: undefined })] }));
  assert.deepEqual(state.entries.map((entry) => entry.id), ['3', '2', '1']);
  // A later message without the setup keeps it; driving is always the host's latest word.
  assert.deepEqual(state.setup, SETUP);
  assert.deepEqual(state.driving, []);

  state = agents.applyAgents(state, message({ activity: [call('3', { outcome: 'failed', message: 'No element matched.' })] }));
  assert.deepEqual(state.entries.map((entry) => entry.id), ['3', '2', '1']);
  assert.equal(state.entries[0].outcome, 'failed');
  assert.equal(state.entries[0].message, 'No element matched.');

  // A new list (after a reconnect) replaces everything.
  state = agents.applyAgents(state, message({ replaces: true, activity: [call('9')], setup: [] }));
  assert.deepEqual(state.entries.map((entry) => entry.id), ['9']);
  assert.deepEqual(state.setup, []);
});

test('keeps as many calls as the host does', () => {
  let state = agents.applyAgents(agents.NO_AGENTS, message({ replaces: true }));
  for (let i = 1; i <= agents.AGENT_ACTIVITY_LIMIT + 5; i += 1) {
    state = agents.applyAgents(state, message({ activity: [call(String(i))] }));
  }
  assert.equal(state.entries.length, agents.AGENT_ACTIVITY_LIMIT);
  assert.equal(state.entries[0].id, String(agents.AGENT_ACTIVITY_LIMIT + 5));
});

test('the popover lists a device’s five latest calls', () => {
  const activity = Array.from({ length: 8 }, (_, i) => call(String(8 - i), { deviceId: i % 4 === 3 ? 'B' : 'A' }));
  const state = agents.applyAgents(agents.NO_AGENTS, message({ replaces: true, activity }));
  assert.deepEqual(agents.entriesFor(state, 'A').map((entry) => entry.id), ['8', '7', '6', '4', '3']);
  assert.deepEqual(agents.entriesFor(state, 'B').map((entry) => entry.id), ['5', '1']);
  assert.deepEqual(agents.entriesFor(state, 'C'), []);
});

test('Clear hides the calls shown, by the host’s clock, and later calls still appear', () => {
  let state = agents.applyAgents(agents.NO_AGENTS, message({ replaces: true, activity: [call('2'), call('1')] }));
  const point = agents.clearPoint(state);
  assert.equal(point, START + 2000);
  state = { ...state, clearedAt: point! };
  assert.deepEqual(agents.visibleEntries(state), []);
  assert.equal(agents.clearPoint(state), null);
  state = agents.applyAgents(state, message({ activity: [call('3')] }));
  assert.deepEqual(agents.visibleEntries(state).map((entry) => entry.id), ['3']);
});

test('says what the Mac says', () => {
  assert.equal(agents.serverStatusText({ status: 'stopped', agents: 0 }), 'Off');
  assert.equal(
    agents.serverStatusText({ status: 'running', agents: 1, address: '~/Library/Application Support/Tether/mcp.sock' }),
    'Running at ~/Library/Application Support/Tether/mcp.sock · 1 agent connected',
  );
  assert.equal(agents.serverStatusText({ status: 'running', agents: 0 }), 'Running · no agents connected');
  assert.equal(agents.serverStatusText({ status: 'running', agents: 3 }), 'Running · 3 agents connected');
  assert.equal(agents.serverStatusText({ status: 'failed', agents: 0, message: 'The socket is in use.' }), 'Failed: The socket is in use.');

  assert.equal(agents.agentCountText({ status: 'stopped', agents: 0 }), 'The server is off.');
  assert.equal(agents.agentCountText({ status: 'running', agents: 0 }), 'No agents are connected now.');
  assert.equal(agents.agentCountText({ status: 'running', agents: 2 }), '2 agents are connected now.');

  assert.equal(agents.emptyActivityText({ status: 'stopped', agents: 0 }), 'Turn on the MCP server to let agents connect.');
  assert.equal(agents.emptyActivityText({ status: 'running', agents: 0 }), 'Calls from connected agents appear here.');

  assert.equal(agents.durationText(call('1')), '42 ms');
  assert.equal(agents.durationText(call('1', { finishedAtMs: START + 1000 + 3500 })), '3.5 s');
  assert.equal(agents.durationText(call('1', { finishedAtMs: undefined })), '');
  assert.equal(agents.timingText(call('0'), 'UTC'), '05:46:40 · 42 ms');
  assert.equal(agents.timingText(call('0', { finishedAtMs: undefined }), 'UTC'), '05:46:40');
});

test('the pill shows while the server is on, failed included, as on the Mac', () => {
  assert.equal(agents.serverIsOn(agents.NO_AGENTS), false);
  const on = agents.applyAgents(agents.NO_AGENTS, message({ replaces: true }));
  assert.equal(agents.serverIsOn(on), true);
  assert.equal(agents.serverIsOn({ ...on, server: { status: 'failed', agents: 0, message: 'x' } }), true);
  assert.equal(agents.serverIsOn({ ...on, server: { status: 'stopped', agents: 0 } }), false);
});

test('asks a version 6 host for the activity and an older host for nothing', () => {
  withStorage(() => {
    const older = new FakeConnection();
    const olderStore = new agents.AgentStore(older);
    older.establish(5);
    assert.deepEqual(older.sent, []);
    assert.equal(olderStore.getSnapshot().available, false);

    const current = new FakeConnection();
    const store = new agents.AgentStore(current);
    current.establish(agents.AGENTS_PROTOCOL_VERSION);
    assert.deepEqual(current.sent, [{ type: 'subscribeAgents' }]);
    let changes = 0;
    store.subscribe(() => { changes += 1; });
    current.emit('agents', message({ replaces: true, activity: [call('1')] }));
    assert.equal(changes, 1);
    assert.equal(store.getSnapshot().available, true);
    assert.deepEqual(store.getSnapshot().entries.map((entry) => entry.id), ['1']);

    // Gone while the connection is down; the next one asks again.
    current.emit('state', { name: 'waiting' });
    assert.equal(store.getSnapshot().available, false);
    current.establish(agents.AGENTS_PROTOCOL_VERSION);
    assert.equal(current.sent.length, 2);
    store.dispose();
    olderStore.dispose();
  });
});

test('Clear is kept for this browser and this host only', () => {
  withStorage((storage) => {
    const connection = new FakeConnection();
    const store = new agents.AgentStore(connection);
    connection.establish(6, 'host-1');
    connection.emit('agents', message({ replaces: true, activity: [call('2'), call('1')] }));
    store.clear();
    assert.deepEqual(agents.visibleEntries(store.getSnapshot()), []);
    // Nothing is sent: the host and the Mac keep their record.
    assert.deepEqual(connection.sent, [{ type: 'subscribeAgents' }]);
    assert.equal(storage.get('tether.remote.agentActivityClearedAt.host-1'), String(START + 2000));

    // After a reload the same calls stay hidden.
    connection.establish(6, 'host-1');
    connection.emit('agents', message({ replaces: true, activity: [call('3'), call('2'), call('1')] }));
    assert.deepEqual(agents.visibleEntries(store.getSnapshot()).map((entry) => entry.id), ['3']);

    // Another host has its own list.
    connection.establish(6, 'host-2');
    connection.emit('agents', message({ replaces: true, activity: [call('2'), call('1')] }));
    assert.equal(agents.visibleEntries(store.getSnapshot()).length, 2);
    store.dispose();
  });
});

test('the Set Up dialog’s state is shared by the tab and the pill', () => {
  const store = new agents.AgentStore(new FakeConnection());
  let changes = 0;
  store.subscribe(() => { changes += 1; });
  store.setSetupOpen(true);
  store.setSetupOpen(true);
  assert.equal(store.getSetupOpen(), true);
  store.setSetupOpen(false);
  assert.equal(changes, 2);
  store.dispose();
});

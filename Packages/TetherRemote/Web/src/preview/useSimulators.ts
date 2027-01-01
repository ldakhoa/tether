import { useEffect, useRef, useState } from 'react';
import { LOG_LIMIT, type LogEntry } from '../lib/tools.ts';
import { previewEvent, type LogLevel } from './diagnostics.ts';
import type { Source } from './preview.ts';
import {
  appPath, changeSimulator, initialSimulators, simulator, simulatorKey, startSimulator,
  type Simulator, type Simulators,
} from './simulators.ts';

export async function readSource(): Promise<Source> {
  const response = await fetch('/preview.json', { cache: 'no-store' });
  if (!response.ok) throw new Error();
  return response.json();
}

function load(source: Source) {
  let saved = null;
  try { saved = sessionStorage.getItem(simulatorKey(source)); } catch { /* In-memory only. */ }
  return initialSimulators(source, location.search, saved);
}

export function useSimulators(source: Source, resetStage: () => void) {
  const [list, setList] = useState<Simulators>(() => load(source));
  const [events, setEvents] = useState<Record<string, LogEntry[]>>({});
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef<AbortController | null>(null);
  const active = list.items.find(item => item.id === list.selected)!;
  const running = active.phase === 'running';

  useEffect(() => {
    try { sessionStorage.setItem(simulatorKey(source), JSON.stringify(list)); } catch { /* In-memory only. */ }
  }, [list, source]);

  useEffect(() => () => pending.current?.abort(), []);

  function update(change: Partial<Simulator>) {
    setList(previous => changeSimulator(previous, active.id, change));
  }

  function log(message: string, level?: LogLevel, id = active.id) {
    const entry = previewEvent(message, level);
    setEvents(prev => ({ ...prev, [id]: [...(prev[id] ?? []).slice(1 - LOG_LIMIT), entry] }));
  }

  function cancel() {
    pending.current?.abort();
    pending.current = null;
    setLoading(false);
    setError('');
  }

  function select(id: string) {
    if (!list.items.some(item => item.id === id)) return;
    if (id !== active.id) {
      cancel();
      setList(previous => ({ ...previous, selected: id }));
    }
    resetStage();
  }

  function create(model: string, name: string) {
    const item = simulator('sim-' + crypto.randomUUID(), model, name, source);
    cancel();
    setList(previous => ({ selected: item.id, items: [...previous.items, item] }));
    log('Created ' + name + '.', 'notice', item.id);
    resetStage();
  }

  function remove() {
    if (active.id === list.items[0].id) return;
    cancel();
    setList(previous => ({
      selected: previous.items[0].id, items: previous.items.filter(item => item.id !== active.id),
    }));
    setEvents(previous => {
      const next = { ...previous };
      delete next[active.id];
      return next;
    });
    resetStage();
  }

  function stop(shutdown: boolean) {
    cancel();
    update({ phase: shutdown ? 'shutdown' : 'idle' });
    log(shutdown ? 'Shut down simulator.' : 'Quit preview.', 'notice');
    if (shutdown) resetStage();
  }

  // Resolve a first install, launch or restart against the original build before
  // replacing a live frame. Changing the selection cancels an in-flight launch.
  async function launch(target = active, search = target.search) {
    if (pending.current) return;
    const request = new AbortController();
    pending.current = request;
    setLoading(true);
    try {
      const current = await readSource();
      if (request.signal.aborted) return;
      if (current.build !== source.build || current.kind !== source.kind || current.swiftWindow !== source.swiftWindow) {
        log('Reload stopped because the build changed.', 'error', target.id);
        setError('A different build is available. Save your notes, then refresh this page.');
        return;
      }
      const next = startSimulator(target, source.build, search);
      if (!target.installed) {
        const result = await fetch(appPath(next, source)!, {
          method: 'HEAD', signal: request.signal, cache: 'no-store', redirect: 'error',
        });
        if (request.signal.aborted) return;
        if (!result.ok || !result.headers.get('Content-Type')?.startsWith('text/html')) throw new Error();
        log('Installed ' + source.name + ' · ' + source.build.slice(0, 12) + '.', 'notice', target.id);
      }
      setError('');
      setList(previous => previous.selected === target.id ? changeSimulator(previous, target.id, next) : previous);
      log(target.phase === 'running' ? 'Reloaded preview.' : 'Launched preview.', 'notice', target.id);
    } catch {
      if (request.signal.aborted) return;
      log('Could not reach the selected build.', 'error', target.id);
      setError(target.phase === 'running' ? 'Could not reach Tether. The current preview is still open.'
        : 'Could not start the selected build. Check the preview server and try again.');
    } finally {
      if (pending.current === request) {
        pending.current = null;
        setLoading(false);
      }
    }
  }

  function boot(id: string) {
    const target = list.items.find(item => item.id === id);
    if (!target || target.phase !== 'shutdown') return;
    select(id);
    void launch(target);
  }

  return {
    list, active, running, loading, error, logs: events[active.id] ?? [],
    log, select, create, update, stop, launch, boot, remove,
  };
}

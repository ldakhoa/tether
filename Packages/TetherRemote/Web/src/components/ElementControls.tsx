import { useState } from 'react';
import { elementActions, elementArguments, elementConditions, scrollDirections } from '../lib/elementActions.ts';
import { replyText } from '../lib/tools.ts';
import { forPeople } from '../lib/wording.ts';
import { errorMessage, type CallTool } from '../types.ts';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';

const options = (items: string[]) => items.map((value) => ({ value, label: value.charAt(0).toUpperCase() + value.slice(1) }));
const conditions = options(elementConditions);
const directions = options(scrollDirections);

export function ElementControls({ callTool, toolNames }: { callTool: CallTool; toolNames: ReadonlySet<string> }) {
  const [action, setAction] = useState('assert_ui');
  const [target, setTarget] = useState('');
  const [role, setRole] = useState('');
  const [other, setOther] = useState('');
  const [condition, setCondition] = useState('visible');
  const [direction, setDirection] = useState('down');
  const [percent, setPercent] = useState(50);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ message: string; failed: boolean } | null>(null);
  const args = elementArguments({ action, target, role, other, condition, direction, percent });
  const actions = elementActions.filter(({ value }) => toolNames.has(value));
  const title = actions.find(({ value }) => value === action)?.label;
  const field = (label: string, value: string, set: (text: string) => void) => (
    <input type="text" className="mac-input" aria-label={label} placeholder={label} spellCheck={false}
      autoComplete="off" value={value} disabled={busy} onChange={(event) => set(event.target.value)} />
  );

  async function run() {
    if (!title || !args || busy) return;
    setBusy(true);
    setResult(null);
    try {
      const message = replyText(await callTool(action, args), 'element action');
      setResult({ message: forPeople(message.trim()) || 'Done.', failed: false });
    } catch (failure) {
      setResult({ message: errorMessage(failure), failed: true });
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="mac-card p-3 flex flex-col gap-2" onSubmit={(event) => { event.preventDefault(); void run(); }}
      onChange={() => setResult(null)}>
      <MacSelect ariaLabel="Element action" value={action} options={actions} disabled={busy}
        onValueChange={(next) => { setAction(next); setOther(''); setResult(null); }} />
      {field(action === 'drag' ? 'Starting element' : 'Element', target, setTarget)}
      {field('Role (optional)', role, setRole)}
      <p className="text-[11px] text-secondary">Use a label or #identifier. Add a role such as Button to distinguish similar elements.</p>
      {action === 'assert_ui' && <MacSelect ariaLabel="Expected state" value={condition} options={conditions}
        onValueChange={(next) => { setCondition(next); setResult(null); }} disabled={busy} />}
      {action === 'scroll' && <>
        <MacSelect ariaLabel="Scroll direction" value={direction} options={directions}
          onValueChange={(next) => { setDirection(next); setResult(null); }} disabled={busy} />
        {field('Scroll container (optional)', other, setOther)}
      </>}
      {action === 'drag' && field('Drop target', other, setOther)}
      {action === 'set_slider' && (
        <div className="flex gap-2 items-center text-[12px] tabular-nums">
          <MacSlider className="flex-1" ariaLabel="Slider percentage" ariaValueText={`${percent}%`}
            min={0} max={100} step={1} value={percent} disabled={busy}
            onValueChange={(next) => { setPercent(next); setResult(null); }} />
          <span className="min-w-[4ch] text-right">{percent}%</span>
        </div>
      )}
      <button className="push-button small primary" type="submit" disabled={!title || busy || !args}>
        {busy ? 'Waiting for device…' : title}
      </button>
      {result && <p role={result.failed ? 'alert' : 'status'}
        className={`text-[11px] break-words ${result.failed ? 'text-error' : 'text-secondary'}`}>{result.message}</p>}
    </form>
  );
}

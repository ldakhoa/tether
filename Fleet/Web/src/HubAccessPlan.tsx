import { useState } from 'react';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { CopyCommand } from './EmptyDevices.tsx';
import { accessFiles, accessPlan, accessTasks, type FilePaths } from './hubAccess.ts';

function Instructions({ action }: { action: string }) {
  const [paths, setPaths] = useState<FilePaths>({});
  const [reviewed, confirm] = useState(false);
  const task = accessTasks.get(action);
  if (!task) return <p role="alert">Choose an HTTPS task.</p>;
  const plan = accessPlan(action, paths);
  return <>
    {task.files.map(field => <label key={field}>{accessFiles[field]}
      <Input value={paths[field] ?? ''} autoComplete="off" spellCheck={false} autoCapitalize="none"
        aria-invalid={plan.field === field} onChange={event => {
          confirm(false);
          setPaths({ ...paths, [field]: event.target.value });
        }} />
    </label>)}
    {plan.error && <p className="text-error" role="alert">{plan.error}</p>}
    {plan.missing && <p role="status">Enter the file paths to prepare the command.</p>}
    {plan.check && <>
      <p>{plan.change ? 'Check first on the hub computer' : 'Run on the hub computer'}</p>
      <CopyCommand key={plan.check} command={plan.check} />
    </>}
    {plan.change && <>
      <p className="text-warning">{task.warning}</p>
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={reviewed} onChange={event => confirm(event.target.checked)} />
        Show the command to make this change
      </label>
      {reviewed && <CopyCommand command={plan.change} />}
    </>}
  </>;
}

function Plan() {
  const [action, choose] = useState('status');
  return <div className="mt-2 grid min-w-0 gap-3">
    <p className="detail">Use the hub’s service account, state directory and public address.
      Enter file paths only. Keep keys and credentials on the hub computer.
      The page runs nothing and clears these fields when you close this section.</p>
    <label>HTTPS task<NativeSelect value={action} onChange={event => choose(event.target.value)}>
      {[...accessTasks].map(([key, task]) => <option key={key} value={key}>{task.label}</option>)}
    </NativeSelect></label>
    <Instructions key={action} action={action} />
  </div>;
}

export function HubAccessPlan() {
  const [open, toggle] = useState(false);
  return <details onToggle={event => toggle(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">Prepare HTTPS commands</summary>
    {open && <Plan />}
  </details>;
}

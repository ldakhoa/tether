import { useState } from 'react';
import { buttonVariants } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { CopyCommand } from './EmptyDevices.tsx';
import { admissionSample } from './hubCondition.ts';

export function AdmissionSample() {
  const [job, select] = useState('nightly');
  const [trial, setTrial] = useState(false);
  const [waiting, setWaiting] = useState('2');
  const [token, setToken] = useState('1');
  const [member, setMember] = useState('3');
  const result = admissionSample(job, trial, waiting, token, member);
  return <details>
    <summary className="cursor-pointer font-medium">Try an admission rule</summary>
    <div className="mt-2 grid min-w-0 gap-3">
      <p>Prepare an example booking with fictional IDs. The file stays in this browser until you download it.</p>
      <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,11rem),1fr))] gap-2">
        <label>Sample job<NativeSelect value={job} onChange={event => select(event.target.value)}>
          <option value="nightly">Nightly</option><option value="release">Release</option>
          <option value="">No job metadata</option>
        </NativeSelect></label>
        <label>Waiting requests<Input type="number" min={0} max={9999} value={waiting} onChange={event => setWaiting(event.target.value)} /></label>
        <label>Token holds<Input type="number" min={0} max={9999} value={token} onChange={event => setToken(event.target.value)} /></label>
        <label>Member holds<Input type="number" min={0} max={9999} value={member} onChange={event => setMember(event.target.value)} /></label>
      </div>
      <label className="grid-cols-[auto_1fr] items-center">
        <input type="checkbox" checked={trial} onChange={event => setTrial(event.target.checked)} />
        Use the Trial token label
      </label>
      {result.text ? <>
        <a className={buttonVariants({ variant: 'outline', className: 'justify-self-start' })}
          href={'data:application/json;charset=utf-8,' + encodeURIComponent(result.text)} download={result.filename}>Download sample</a>
        <p className="wrap-anywhere">{result.filename}</p>
        <p>If the hub is on another computer, copy the file there. Run this command in the folder containing the file.
          It runs the configured admission program once and prints its decision. No device is booked.</p>
        <CopyCommand key={result.command} command={result.command} />
      </> : <p role="alert" className="text-error">{result.error}</p>}
    </div>
  </details>;
}

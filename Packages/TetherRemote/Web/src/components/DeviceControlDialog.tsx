// Mirrors DeviceControlSheet in the Mac app. Signing identities stay on the
// host, so Team offers its configured choice or a manually entered ID.
import { Circle, CircleAlert, CircleCheck, CircleHelp, CircleMinus, LoaderCircle, Smartphone, Tablet } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { changeControl, controlChecklist, readControl, signingProblem, type ControlCall, type ControlStatus } from '../lib/deviceControl.ts';
import { errorMessage, type Device } from '../types.ts';
import { MacDisclosure } from '../ui/MacCollapsible.tsx';
import { DestructiveButton, MacSection } from '../ui/MacControls.tsx';
import { DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { pageSessions } from './Sessions.tsx';

const runnerMessages = {
  building: 'Building and signing it. This can take a few minutes the first time.',
  starting: 'Installing it and starting it on the device.',
  running: 'Running. Agents can read the screen’s elements and type any text.',
  installed: 'Installed. It starts when an agent needs a feature that requires the runner.',
  failed: 'The test runner couldn’t start. Check signing and Enable UI Automation, then try again.',
  notSetUp: '',
};

// DeviceControlStage, in order.
const stages = ['Connect to the device’s input service', 'Build and sign the test runner',
  'Install it and start it on the device', 'Read the screen, without touching it'];
const row = 'flex items-center justify-between gap-3 px-2.5 py-2.5';
const caption = 'text-[11px] leading-snug text-secondary';
const spinner = <LoaderCircle className="size-4 animate-spin text-secondary shrink-0" />;
const check = <CircleCheck className="size-4 text-success shrink-0" />;

function Outcome({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return <div className="mac-card flex items-start gap-3 p-3">
    <div className="size-5 grid place-items-center shrink-0 [&>svg]:max-w-full" aria-hidden>{icon}</div>
    <div className="min-w-0 break-words">
      <h3 className="font-semibold leading-5 mb-0.5">{title}</h3>
      <div className="text-[12px] text-secondary">{children}</div>
    </div>
  </div>;
}

export function DeviceControlDialog({ device, call, onClose, onChange }: {
  device: Device;
  call: ControlCall;
  onClose: () => void;
  onChange: (id: string) => void;
}) {
  const dialog = useModal(true);
  const setup = useRef<AbortController | null>(null);
  const [status, setStatus] = useState<ControlStatus>();
  const [manual, setManual] = useState(false);
  const [team, setTeam] = useState('');
  const [prefix, setPrefix] = useState('');
  const [automation, setAutomation] = useState(false);
  const [busy, setBusy] = useState<'setup' | 'remove'>();
  const [error, setError] = useState('');
  const [removed, setRemoved] = useState('');
  const [refresh, setRefresh] = useState(0);
  const checked = useRef(-1);
  const [checking, setChecking] = useState(false);
  const [readError, setReadError] = useState('');
  const id = device.id;
  const word = device.platform === 'ipadOs' ? 'iPad' : 'iPhone';
  const Glyph = word === 'iPad' ? Tablet : Smartphone;

  // Read lock state when the sheet opens or Check Again is pressed. Progress
  // polling only reads the daemon's state, without contacting the device.
  useEffect(() => {
    if (busy === 'remove' || removed) return;
    let current = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read(checkLock: boolean) {
      if (checkLock) setChecking(true);
      try {
        const next = await readControl(call, id, pageSessions, checkLock);
        if (!current) return;
        setStatus(previous => checkLock ? next : { ...next, locked: previous?.locked });
        setReadError('');
        const active = busy || next.stage != null || next.runner === 'building' || next.runner === 'starting';
        timer = setTimeout(() => read(false), active ? 1000 : 4000);
      } catch (cause) {
        if (!current) return;
        if (busy) timer = setTimeout(() => read(false), 1000);
        else setReadError(errorMessage(cause));
      } finally {
        if (current && checkLock) {
          checked.current = refresh;
          setChecking(false);
        }
      }
    }
    void read(!busy && checked.current !== refresh);
    return () => { current = false; clearTimeout(timer); };
  }, [call, id, busy, refresh, removed, device.state]);

  const enabled = status?.enabled;
  const runner = status?.runner;
  const signing = status && (!enabled || runner === 'failed' || runner === 'notSetUp' || (!runner && status.live && !status.hasTeam));
  const typed = manual || (status && !status.live && !status.hasTeam);
  const includesRunner = typed || status?.hasTeam;
  const checklist = controlChecklist(device, status?.locked);
  const problem = !status || !signing ? '' :
    device.state !== 'booted' ? device.unavailabilityReason || 'Connect the device first.' :
    typed && !team.trim() ? 'Enter the team ID from Xcode › Settings › Accounts.' :
    signingProblem(status, team.trim(), prefix.trim()) ||
    (includesRunner && !automation ? 'Turn on Enable UI Automation on the device, then turn it on here too.' :
      checklist.some(item => item.done === false) ? 'Finish the steps on the device first.' : '');
  const stage = status?.stage;
  const editing = status && !busy && stage == null && !removed && !readError;
  const settingUp = !removed && !enabled && busy !== 'remove';

  async function change(remove: boolean) {
    if (!editing || (!remove && (problem || checking || !signing || (enabled && !includesRunner)))) return;
    const session = pageSessions.controlKey(id);
    setup.current = remove ? null : new AbortController();
    setBusy(remove ? 'remove' : 'setup');
    setError('');
    try {
      const answer = await changeControl(call, id, remove, team.trim(), prefix.trim(), setup.current?.signal);
      if (session && session !== pageSessions.controlKey(id)) return;
      onChange(id);
      if (!dialog.current?.open) return;
      if (remove) setRemoved(answer);
      setManual(false);
      setTeam('');
      setPrefix('');
      setAutomation(false);
    } catch (cause) {
      if (dialog.current?.open) setError(errorMessage(cause));
    } finally {
      setup.current = null;
      if (dialog.current?.open) {
        setStatus(undefined);
        setBusy(undefined);
      }
    }
  }

  function close() {
    setup.current?.abort();
    dialog.current?.close();
  }

  const toggle = <div className={row}>
    <div>
      <label htmlFor="automation">Enable UI Automation is on</label>
      <p className={caption}>On the {word}, open Settings › Developer › Enable UI Automation.
        Tether can’t read this switch. Without it, iOS asks for the passcode each time the runner starts.</p>
    </div>
    <MacSwitch id="automation" checked={automation} onCheckedChange={setAutomation} />
  </div>;

  return (
    <dialog ref={dialog} className="dialog control-dialog" aria-labelledby="control-title" onClose={onClose}
      onCancel={() => setup.current?.abort()}>
      <form className="flex flex-col gap-3 text-[13px] leading-snug" onSubmit={event => {
        event.preventDefault();
        if (editing && !enabled) void change(false);
      }}>
        <DialogHeader
          id="control-title"
          title={`${settingUp ? 'Set Up Control of' : 'Control of'} ${device.name}`}
          icon={<Glyph className="ml-1 size-7 text-accent shrink-0" strokeWidth={1.5} aria-hidden />}
          subtitle={settingUp && status && (status.live
            ? `Tether sends touches, keys and buttons to this ${word} over its own input service, as they happen. Nothing is installed for that, and you can remove control at any time.`
            : `Tether builds a small UI test runner signed with your Apple developer team, installs it on this ${word} and runs it while Tether controls the ${word}. Agents can then tap and type on it. You can remove it at any time.`)}
        />

        {(readError || error) && <div role="alert">
          <Outcome icon={<CircleAlert className="text-error" />} title={readError ? 'Couldn’t check the device' : 'Request didn’t finish'}>
            {readError || error}
          </Outcome>
        </div>}
        {removed ? <Outcome icon={<CircleCheck className="text-secondary" />} title="Control removed">{removed}</Outcome>
          : busy === 'remove' ? <Outcome icon={spinner} title="Removing control…">
            Approve in the terminal running tether serve. Tether will stop the test runner and remove it from {device.name}. You can close this sheet while you wait.
          </Outcome>
          : stage != null ? <div role="status">
            <MacSection>{stages.slice(0, status?.live && stage === 0 ? 1 : stages.length).map((label, i) =>
              <div key={label} className="flex items-center gap-2.5 px-3 py-2">
                {i < stage ? check : i === stage ? spinner : <Circle className="size-4 text-secondary" />}
                <span className={i > stage ? 'text-secondary' : ''}>{label}</span>
              </div>)}</MacSection>
            <p className={caption}>Keep the {word} unlocked and nearby. The first build can take a few minutes.</p>
          </div>
          : busy ? <Outcome icon={spinner} title="Setting up control…">
            Approve the request in the terminal running tether serve. Keep the {word} connected and unlocked.
          </Outcome>
          : !status && !readError ? <div className="flex items-center gap-2">{spinner} Checking the device…</div> : null}

        {editing && !enabled && <MacSection title={`On the ${word}`} action={
          <button type="button" className="text-accent text-[11px]" disabled={checking} onClick={() => setRefresh(n => n + 1)}>
            {checking ? 'Checking…' : 'Check Again'}
          </button>}>
          <div className="divide-y divide-separator">
            {checklist.map(item => <div key={item.title} className="flex items-start gap-2 px-3 py-2">
              {item.done ? check : item.done === false ? <CircleAlert className="text-warning size-4 shrink-0" />
                : <CircleHelp className="text-secondary size-4 shrink-0" />}
              <div>{item.title}{!item.done && <p className={caption}>{item.hint}</p>}</div>
            </div>)}
            {!status.live && toggle}
          </div>
        </MacSection>}

        {editing && enabled && <Outcome icon={<CircleCheck className="size-5 fill-success text-white" />} title={`Tether can control ${device.name}`}>
          You and agents can now tap, swipe, press buttons and type on this {word}. {status.live
            ? 'Touches go to it live, over its own input service.' : 'Tether starts the test runner when it’s needed.'}
          {' '}Remove Control stops this and takes the test runner off the {word} if it’s there.
        </Outcome>}

        {editing && (signing || runner) && <div className="flex flex-col gap-1.5">
          <MacSection title={!status.live ? 'Signing' : signing && !status.hasTeam ? 'Test Runner (Optional)' : 'Test Runner'}>
            <div className="divide-y divide-separator">
              {runner && runner !== 'notSetUp' && <div role="status" className="flex gap-2 items-start px-3 py-2 break-words">
                {runner === 'failed' ? <CircleAlert className="size-4 text-error shrink-0" />
                  : runner === 'starting' || runner === 'building' ? spinner : check}
                <span className="min-w-0">{runnerMessages[runner]}</span>
              </div>}
              {signing && <>
                <div className={row}>
                  <label htmlFor="control-team">Team</label>
                  <MacSelect
                    id="control-team"
                    ariaLabel="Team"
                    variant="form"
                    container={dialog}
                    value={typed ? 'other' : 'default'}
                    options={[
                      ...(status.hasTeam || status.live
                        ? [{ value: 'default', label: status.hasTeam ? 'Host’s team' : 'None' }]
                        : []),
                      { value: 'other', label: 'Other…' },
                    ]}
                    onValueChange={value => {
                      setManual(value === 'other');
                      setTeam(''); setPrefix(''); setAutomation(false);
                    }}
                  />
                </div>
                {typed && <label className={row}>Team ID
                  <input className="mac-input" style={{ width: '55%' }} value={team} spellCheck={false} autoComplete="off"
                    placeholder="10 letters and digits" onChange={e => setTeam(e.target.value)} />
                </label>}
                {includesRunner && <MacDisclosure title="Bundle ID Prefix">
                  <label className="flex items-center justify-between gap-3 pl-5 pb-2">Prefix
                    <input className="mac-input" style={{ width: '65%' }} value={prefix} placeholder="Host default" spellCheck={false}
                      onChange={e => setPrefix(e.target.value)} />
                  </label>
                  <p className={`${caption} pl-5`}>Use a prefix your team may register. Tether remembers signing choices on this host.</p>
                </MacDisclosure>}
                {status.live && includesRunner && toggle}
                {enabled && <div className="dialog-actions px-2.5 py-2.5">
                  {(problem || !includesRunner) && <p className={caption}>{problem || 'Choose a team to sign the test runner with.'}</p>}
                  <button type="button" className="push-button shrink-0" disabled={!!problem || !includesRunner || checking}
                    onClick={() => void change(false)}>{runner === 'failed' || error ? 'Try Again' : 'Install Test Runner'}</button>
                </div>}
              </>}
            </div>
          </MacSection>
          {signing && status.live && <p className={caption + ' mx-2.5 mt-1'}>On supported devices, live accessibility can read the screen without a runner.
            The runner adds a fallback, identifies the app in front and lets agents type any text.
            With a team, Tether builds and installs it in the background. Without one, nothing is installed.</p>}
        </div>}

        <footer className="dialog-actions">
          {removed ? <button type="button" className="push-button mr-auto" onClick={() => { setRemoved(''); setRefresh(n => n + 1); }}>Set Up Again…</button>
            : editing && enabled ? <DestructiveButton icon={CircleMinus} className="mr-auto" onClick={() => void change(true)}>Remove Control</DestructiveButton>
            : editing && <p className={caption + ' mr-auto'}>{problem || 'Approve in the terminal running tether serve.'}</p>}
          {readError && !busy && <button type="button" className="push-button" onClick={() => setRefresh(n => n + 1)}>Check Again</button>}
          {busy || stage != null
            ? <button type="button" className="push-button" onClick={close}>{busy === 'setup' ? 'Cancel' : 'Close'}</button>
            : <button type="button" className={enabled || removed ? 'push-button primary' : 'push-button'} onClick={close}>
              {enabled || removed ? 'Done' : 'Cancel'}
            </button>}
          {editing && !enabled && <button type="submit" className="push-button primary" disabled={!!problem || checking}>
            {error ? 'Try Again' : 'Set Up'}
          </button>}
        </footer>
      </form>
    </dialog>
  );
}

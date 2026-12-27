import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { FilterTabs } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { HubRefusal, message, segment } from './hubRequest.ts';
import { agentStatus } from './macOperations.ts';
import { SecretField } from './SecretField.tsx';
import {
  addHost, hostsRoute, invitesRoute, planUpdate, removeHost, removeInvite, startUpdate, updateReason,
  type HostUpdate, type JoinInstructions, type ManagedHost, type UpdateRow,
} from './hostManagement.ts';

const guide = 'https://github.com/ldakhoa/tether/blob/main/docs/';
const systems = [{ value: 'mac', label: 'Mac' }, { value: 'linux', label: 'Linux' }, { value: 'windows', label: 'Windows' }];
/// What to do with the command on each system, and what the computer needs before it.
const steps: Record<string, { does: string; first: ReactNode }> = {
  mac: {
    does: 'Run this command in Terminal on that Mac, or paste it in the Tether app under Settings ▸ Remote ▸ Join Fleet. Either asks which simulators and emulators to share.',
    first: <>A new Mac needs Tether first: <code className="select-all">brew install --formula ldakhoa/tether/tether</code></>,
  },
  linux: {
    does: 'Run this command on that machine. It checks the machine and asks which Android to lend: one emulator at a time, new for each use.',
    first: <>A new machine needs <a className="underline" href={guide + 'fleet-cli.md#install'} target="_blank" rel="noreferrer">tether-fleet</a> and <a className="underline"
      href={guide + 'fleet-disposable-workers.md#workers-on-a-linux-machine'} target="_blank" rel="noreferrer">an Android SDK</a> first.</>,
  },
  windows: {
    does: 'Run this command in Ubuntu (WSL 2) on that PC. It checks the PC and asks which Android to lend: one emulator at a time, new for each use.',
    first: <>A new PC needs Windows 11, Ubuntu and an Android SDK first: <a className="underline" href={guide + 'fleet-disposable-workers.md#a-windows-pc'}
      target="_blank" rel="noreferrer">set up a Windows PC</a>.</>,
  },
};

function JoinToken({ receipt, close }: { receipt: JoinInstructions; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [system, choose] = useState('mac');
  const shown = steps[system];
  const command = system === 'mac' ? receipt.join.command : receipt.join.linux_command;
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  useEffect(() => {
    window.addEventListener('pagehide', close);
    return () => window.removeEventListener('pagehide', close);
  }, [close]);
  return <dialog ref={dialog} aria-labelledby="joined-name" onCancel={event => event.preventDefault()}
    className="max-h-[85dvh] w-[min(460px,92vw)] overflow-y-auto border border-border p-5 text-foreground wrap-anywhere">
    <h2 id="joined-name">Join {receipt.host.name}</h2>
    {system === 'mac' && <p className="my-3">{receipt.grants}</p>}
    <div className="my-3"><FilterTabs ariaLabel="System of the computer" options={systems} value={system} onValueChange={choose} /></div>
    <p className="mt-3">{shown.does}</p>
    <SecretField key={system} label="Join command" value={command} covered={command.replace(/'[^']*'/, "'••••••••••••'")} />
    <p className="my-3 text-xs text-secondary">It works once, within {Math.round(receipt.join.expires_in / 60)} minutes, and won’t be shown again.</p>
    <p className="my-3 text-xs text-secondary">{shown.first}</p>
    {system === 'mac' && <details className="my-3">
      <summary>Use a token instead</summary>
      <p className="mt-3">For a script, or an older Tether app under Settings ▸ Remote ▸ Join Fleet. It stops working once the link above is used.</p>
      <SecretField label="Mac token" value={receipt.token} />
      <p>For a script, save it on the Mac in a file only you can read, and replace the file placeholder with that file’s path.</p>
      <code className="my-3 block">{receipt.command}</code>
    </details>}
    <Button variant="outline" onClick={close}>Done</Button>
  </dialog>;
}

function UpdateRows({ rows }: { rows: UpdateRow[] }) {
  return <ul className="divide-y divide-separator text-xs wrap-anywhere">
    {rows.map(row => <li key={row.id} className="py-2">
      <strong>{row.name}</strong> · {[row.runs, row.result, row.stage, updateReason(row)].filter(Boolean).join(' · ')}
      {row.down && <p className="text-error" role="alert">Tether could not restart. Check this Mac now.</p>}
      {row.workers?.length ? <p>Updated together · {row.workers.map(worker => worker.name).join(', ')}</p> : null}
      {row.shared_installation && <p className="text-warning">Other supervisors share this installation.</p>}
    </li>)}
  </ul>;
}

function Progress({ id, done }: { id: string; done: () => void }) {
  const [settled, finish] = useState(false);
  const read = useHubRead<HostUpdate>(hostsRoute + '/updates/' + segment(id), 0, settled ? 0 : 3000);
  const ended = read.result?.value?.settled;
  useEffect(() => {
    if (ended && !settled) { finish(true); done(); }
  }, [ended, settled, done]);
  return <HubPanel read={read} label="update status">{job => <>
    <p className="mt-3" role="status">Tether {job.version} · {job.settled ? 'Finished' : 'Updating…'}</p>
    <UpdateRows rows={job.hosts} />
  </>}</HubPanel>;
}

type Review = Awaited<ReturnType<typeof planUpdate>>;

function Updates({ hosts, allowed, refresh }: { hosts: ManagedHost[]; allowed: boolean; refresh: () => void }) {
  const [selection, select] = useState<string[]>([]);
  const [version, edit] = useState('');
  const [now, force] = useState(false);
  const [plan, review] = useState<Review>();
  const [busy, pending] = useState(false);
  const [error, fail] = useState('');
  const [status, track] = useState('');
  const chosen = hosts.filter(host => selection.includes(host.id));
  function report(error: unknown) {
    fail(message(error));
    if (error instanceof HubRefusal && error.status === 409 && error.reply.id) track(error.reply.id);
  }
  return <div className="py-3">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h3 className="font-medium">Update Tether</h3>
      <Button variant="outline" hub onClick={() => track('latest')}>Latest update</Button>
    </div>
    {status && <Progress key={status} id={status} done={refresh} />}
    {allowed && hosts.length > 0 && <fieldset disabled={busy} className="mt-2 grid min-w-0 gap-3">
      <legend className="mb-2 text-xs text-secondary">Only selected Macs that allow updates will install Tether.</legend>
      <div className="flex flex-wrap items-center gap-3">
        <Button variant="outline" onClick={() => select(chosen.length === hosts.length ? [] : hosts.map(host => host.id))}>
          {chosen.length === hosts.length ? 'Clear all' : 'Select all'}
        </Button>
        {hosts.map(host => <label className="flex items-center gap-2 wrap-anywhere" key={host.id}>
          <input type="checkbox" checked={selection.includes(host.id)} onChange={event =>
            select(event.target.checked ? [...selection, host.id] : selection.filter(id => id !== host.id))} />{host.name}
        </label>)}
      </div>
      <label className="grid gap-1">Released version
        <Input value={version} onChange={event => edit(event.target.value)} placeholder="Same as hub" autoComplete="off" />
      </label>
      <label className="flex items-center gap-2"><input type="checkbox" checked={now} onChange={event => force(event.target.checked)} />
        Start immediately, even if agents lose their devices</label>
      <Button hub className="justify-self-start" disabled={!chosen.length || busy} aria-haspopup="dialog" onClick={async () => {
        pending(true);
        fail('');
        try { review(await planUpdate(chosen.map(host => host.id), version, now)); }
        catch (error) { report(error); }
        finally { pending(false); }
      }}>{busy ? 'Checking…' : 'Review update'}</Button>
    </fieldset>}
    {error && <p className="text-error" role="alert">{error}</p>}
    {plan && <ConfirmChange title={'Update to Tether ' + plan.version + '?'} action="Start update"
      disabled={!allowed || !plan.hosts.some(row => row.result === 'update')} destructive={plan.now}
      close={() => review(undefined)} confirm={async () => {
        try {
          const job = await startUpdate(plan);
          track(job.id);
          select([]);
          force(false);
        } catch (error) { report(error); throw error; }
      }}>
      <UpdateRows rows={plan.hosts} />
      <p>Macs restart one at a time. The update continues after you leave this page.</p>
      {plan.hosts.some(host => host.workers?.length) &&
        <p>All Tether services that share this installation restart together, including the listed workers.</p>}
      <p>{plan.now ? 'Agents lose their devices immediately.' : 'Each Mac waits for agents to finish.'}</p>
    </ConfirmChange>}
  </div>;
}

interface Invite { id: string; name: string; created: number }

function JoinLinks({ allowed }: { allowed: boolean }) {
  const read = useHubRead<{ invites: Invite[] }>(invitesRoute, 0);
  const [target, choose] = useState<Invite>();
  const [status, say] = useState('');
  return <>
    <h3 className="mt-3 font-medium">Join links</h3>
    <p className="my-1 text-xs text-secondary">Invite members by email in <a href="#team" className="text-accent-text hover:underline">Team</a>.</p>
    {status && <p role="status">{status}</p>}
    <HubPanel read={read} label="join links">{({ invites }) => !invites.length
      ? <p className="text-xs text-secondary">No older join links.</p>
      : invites.map(invite => <div key={invite.id} className="flex flex-wrap items-center justify-between gap-2 py-2 wrap-anywhere">
        <span>{invite.name} · {new Date(invite.created * 1000).toLocaleDateString()}</span>
        {allowed && <Button variant="outline" aria-label={'Remove link for ' + invite.name} aria-haspopup="dialog"
          onClick={() => choose(invite)}>Remove link…</Button>}
      </div>)}</HubPanel>
    {target && <ConfirmChange title={'Remove the link for ' + target.name + '?'} action="Remove link" disabled={!allowed}
      close={() => { choose(undefined); read.reload(); }} confirm={async () => {
        await removeInvite(target.id);
        say('Removed the link for ' + target.name + '.');
      }}><p>People with this link will no longer be able to join.</p></ConfirmChange>}
  </>;
}

export function ManageMacs({ allowed }: { allowed: boolean }) {
  const read = useHubRead<{ hosts: ManagedHost[] }>(hostsRoute, 0);
  const [name, write] = useState('');
  const [confirm, type] = useState('');
  const [adding, add] = useState(false);
  const [target, choose] = useState<ManagedHost>();
  const [receipt, show] = useState<JoinInstructions>();
  const [status, say] = useState('');
  return <>
    <h2>Macs</h2>
    <div className="flex flex-wrap items-end gap-2 py-3">
      {allowed && <>
        <label className="grid min-w-0 flex-1 basis-40 gap-1">New computer name
          <Input value={name} autoComplete="off" onChange={event => write(event.target.value)} />
        </label>
        <Button hub disabled={!name.trim()} aria-haspopup="dialog" onClick={() => { type(''); add(true); }}>Add computer…</Button>
      </>}
      <Button variant="outline" onClick={read.reload} hub>Refresh Macs</Button>
    </div>
    {status && <p role="status">{status}</p>}
    <HubPanel read={read} label="Macs">{({ hosts }) => <>
      {!hosts.length && <p className="fleet-empty">No Macs in this fleet.</p>}
      {hosts.map(host => <div key={host.id} className="flex flex-wrap items-center justify-between gap-2 border-b border-separator py-3 wrap-anywhere">
        <div className="min-w-0 flex-1 basis-52">
          <strong>{host.name}</strong> · {host.tether_version ?? 'Version unknown'}
          <p className="text-xs text-secondary">{agentStatus(host)} · Updates {host.takes_updates == null ? 'unknown' : host.takes_updates ? 'allowed' : 'managed on the machine'}</p>
          {host.newest_version && <p>Available · {host.newest_version}</p>}
          {host.updating && <p>Updating to {host.updating.version} · {host.updating.stage}</p>}
          {host.update_failed && <p className="text-error">{host.update_failed.down && <strong role="alert">Tether could not restart. Check this Mac now. </strong>}
            {[host.update_failed.version, host.update_failed.stage, host.update_failed.message].filter(Boolean).join(' · ')}</p>}
          {!host.connected && host.last_seen && <p>Last seen {new Date(host.last_seen * 1000).toLocaleString()}</p>}
          {host.retires_at && <p>Leaves on {new Date(host.retires_at * 1000).toLocaleString()}</p>}
          {host.kept_because && <p>Kept · {host.kept_because}</p>}
        </div>
        <Button variant="outline" aria-haspopup="dialog" aria-label={'Remove Mac ' + host.name}
          onClick={() => { type(''); choose(host); }}>Remove…</Button>
      </div>)}
      <Updates hosts={hosts} allowed={allowed} refresh={read.reload} />
    </>}</HubPanel>
    {adding && <ConfirmChange title={'Add ' + name.trim() + '?'} action="Add computer" destructive={false}
      disabled={!allowed || confirm !== name.trim()} close={() => add(false)} confirm={async () => {
        show(await addHost(name, confirm));
        write('');
        read.reload();
      }}>
      <p>Every fleet member can use what this computer offers without anyone there approving.</p>
      <label>Type the name to confirm<Input value={confirm} onChange={event => type(event.target.value)} autoComplete="off" /></label>
    </ConfirmChange>}
    {target && <ConfirmChange title={'Remove ' + target.name + '?'} action="Remove Mac" disabled={confirm !== target.name}
      close={() => { choose(undefined); read.reload(); }} confirm={async () => {
        await removeHost(target, confirm);
        say('Removed ' + target.name + '.');
      }}>
      <p>This ends all its sessions and immediately revokes its token. {agentStatus(target)}.</p>
      <label>Type the name to confirm<Input value={confirm} onChange={event => type(event.target.value)} autoComplete="off" /></label>
    </ConfirmChange>}
    {receipt && <JoinToken receipt={receipt} close={() => show(undefined)} />}
    <JoinLinks allowed={allowed} />
  </>;
}

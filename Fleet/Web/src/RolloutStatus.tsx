import {
  incidents, migrationLabel, phaseLabel, roleLabel, rollbackLabel, stateLabel, type Machine, type Rollout,
} from './rolloutStatus.ts';

const guidance = {
  disabled: 'Review service compatibility and the approved release before scheduling updates.',
  paused: 'Review the active machines and remaining maintenance time before resuming.',
  stopped: 'Further updates are blocked. Review the incident and recovery steps for each affected machine.',
  complete: 'Every machine reports the target version.',
  running: 'This is a snapshot. Open a newer report to see further progress.',
};

function name(machine: Machine) {
  return `Machine ${machine.slot} · ${roleLabel[machine.role]}`;
}

// Operator intent and a failed return can both follow the original incident.
function issues(machine: Machine) {
  const reasons = new Set<keyof typeof incidents>();
  if (machine.operatorStopped) reasons.add('operator_stop');
  if (machine.incident) reasons.add(machine.incident);
  if (machine.rollback === 'failed') reasons.add('rollback');
  return [...reasons];
}

function MachineStatus({ machine, pilot }: { machine: Machine; pilot: boolean }) {
  const { phase, slot } = machine;
  const reasons = issues(machine);
  const tone = reasons.some(reason => reason !== 'operator_stop') ? 'text-error' : 'text-warning';
  return <li className="rollout-card fleet-card" id={`machine-${slot}`} tabIndex={-1}>
    <div className="rollout-line">
      <h3 className="font-semibold">{name(machine)}{pilot && ' · Pilot'}</h3>
      <span className={reasons.length ? tone : ''}>{phaseLabel[phase]}</span>
    </div>
    <dl>
      <div><dt>Prior version</dt><dd>{machine.prior}</dd></div>
      <div><dt>Observed version</dt><dd>{machine.observed ?? 'Unknown'}</dd></div>
      <div><dt>Migration</dt><dd>{migrationLabel[machine.migration]}</dd></div>
      <div><dt>Rollback</dt><dd>{rollbackLabel[machine.rollback]}</dd></div>
      <div><dt>Downgrade approved</dt><dd>{machine.downgradeApproved ? 'Yes' : 'No'}</dd></div>
    </dl>
    {reasons.map(incident => <div className="rollout-incident" key={incident}>
      <h4 className={incident === 'operator_stop' ? 'text-warning' : 'text-error'}>{incidents[incident][0]}</h4>
      <p>{incidents[incident][1]}</p>
    </div>)}
    {phase === 'quarantined' && !reasons.includes('rollback') &&
      <p>Keep this machine out of service until an operator confirms recovery.</p>}
    {phase === 'restored' && <p>Check that the prior version works before planning another update.</p>}
  </li>;
}

export function RolloutStatus({ report }: { report: Rollout }) {
  const { machines, target, state } = report;
  const pilot = machines.find(row => row.slot === report.pilot);
  const verified = machines.filter(row => row.phase === 'verified').length;
  const affected = machines.flatMap(row => {
    const reasons = issues(row);
    return reasons.length ? [{ slot: row.slot, reason: reasons.map(reason => incidents[reason][0]).join(' · ') }] : [];
  });
  return <>
    <section className="rollout-card" aria-label="Rollout progress">
      <div className="rollout-line">
        <h2 className="font-semibold">Target {target}</h2>
        <strong>{stateLabel[state]}</strong>
      </div>
      <div>
        <label htmlFor="verified">{verified} of {machines.length} verified</label>
        <progress id="verified" max={machines.length} value={verified} />
      </div>
      {pilot ? <div className="rollout-line">
        <p>Pilot · Machine {pilot.slot}</p>
        <p>{pilot.healthSeconds} of 600 healthy seconds</p>
      </div> : <p>No pilot selected</p>}
      {report.recoveryPending
        ? <p><strong>Recovery pending.</strong> Further updates are blocked. Resuming this simulation checkpoint
          can only check and finish recovery.</p>
        : <p className="text-xs text-secondary">{guidance[state]}</p>}
      {affected.length > 0 && <nav aria-label="Incidents">
        {affected.map(row => <a key={row.slot} href={`#machine-${row.slot}`}>
          Machine {row.slot} · {row.reason}
        </a>)}
      </nav>}
    </section>
    <div role="region" aria-labelledby="machines">
      <h2 className="mb-2 font-semibold" id="machines">Machines</h2>
      <ol>{machines.map(row => <MachineStatus key={row.slot} machine={row} pilot={row === pilot} />)}</ol>
    </div>
  </>;
}

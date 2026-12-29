import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Choice } from './Filters.tsx';
import { HubPanel, useHubRead } from './HubPanel.tsx';
import {
  chartRows, displayTime, groups, metricNotes, metrics, periods, timings, usagePath, usageView,
  type Group, type Metric, type Percentile, type Usage,
} from './bookingUsage.ts';

export function BookingUsage() {
  const [since, range] = useState('7d');
  const [by, group] = useState<Group>('mac');
  const [metric, measure] = useState<Metric>('bookings');
  const [percentile, rank] = useState<Percentile>('p50');
  const [limit, show] = useState(20);
  const read = useHubRead<Usage>(usagePath(since, by), 0);
  const timing = metric in timings;
  return <>
    <div className="my-3 flex flex-wrap items-end gap-2">
      <label className="grid gap-1 text-xs">Period
        <Choice ariaLabel="Period" value={since} options={Object.entries(periods).map(([value, label]) => ({ value, label }))}
          onValueChange={value => { range(value); show(20); }} />
      </label>
      <label className="grid gap-1 text-xs">Group by
        <Choice ariaLabel="Group by" value={by} options={Object.entries(groups).map(([value, label]) => ({ value, label }))}
          onValueChange={value => {
            group(value as Group);
            show(20);
          }} />
      </label>
      <label className="grid min-w-0 gap-1 text-xs">Measure
        <Choice ariaLabel="Measure" value={metric} options={Object.entries(metrics)
          .map(([value, label]) => ({ value, label }))}
          onValueChange={value => measure(value as Metric)} />
      </label>
      {timing && <label className="grid min-w-0 gap-1 text-xs">Percentile
        <Choice ariaLabel="Percentile" value={percentile}
          options={[{ value: 'p50', label: 'Median' }, { value: 'p90', label: '90th percentile' }]}
          onValueChange={value => rank(value as Percentile)} />
      </label>}
      <Button variant="outline" hub onClick={read.reload}>Refresh usage</Button>
    </div>
    <HubPanel read={read} label="booking usage">{data => {
      const rows = chartRows(data.groups, metric, percentile);
      const reasons = Object.entries(data.refusalReasons).sort((a, b) => b[1] - a[1]);
      const total = data.total;
      const idle = total.idle;
      const overall = total[metric];
      const view = usageView(total, metric, by);
      return <>
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-secondary">
          <p>Since {new Date(data.since * 1000).toLocaleString()}</p>
          <a href={usagePath(since, by, true)} download className="fleet-inline-link text-accent-text hover:underline">Download usage CSV</a>
        </div>
        <dl className="my-3 grid grid-cols-2 gap-3 border-y border-separator py-3 sm:grid-cols-3 lg:grid-cols-6">
          {(['requests', 'bookings', 'device_ms', 'refusals', 'queue_ms', 'connect_ms'] as const).map(key => {
            const value = total[key];
            if (value == null) return null;
            return <div key={key}>
              <dt className="text-xs text-secondary">{metrics[key]}{typeof value === 'object' && ' · ' + percentile}</dt>
              <dd className="mt-1 font-medium tabular-nums">{typeof value === 'object' ? displayTime(value[percentile])
                : key === 'device_ms' ? displayTime(value) : value.toLocaleString()}</dd>
            </div>;
          })}
        </dl>
        {total.expired != null && total.missing_frames != null && <p className="text-xs text-secondary">
          Expired {total.expired.toLocaleString()} · No recorded frame {total.missing_frames.toLocaleString()}
        </p>}
        {idle && idle.retirements > 0 && <div className="my-3 text-xs text-secondary">
          <p>Unused warm workers · {idle.duration_ms.samples.toLocaleString()} samples · Total {idle.unused_ms == null ? 'unknown' : displayTime(idle.unused_ms)}
            {' '}· p50 {displayTime(idle.duration_ms.p50)} · p90 {displayTime(idle.duration_ms.p90)}</p>
          <p>Across {idle.retirements.toLocaleString()} retained retirement notices, {idle.unclassified.toLocaleString()} unclassified.
            {' '}Only workers retired without a claim contribute time. Event retention may cover a shorter period.</p>
        </div>}
        {view === 'empty' ? <p className="fleet-empty">
          {idle?.retirements ? 'No bookings' : 'No usage'} in this period. Try a longer period.
        </p> :
          view === 'ungranted' ? <div role="status" className="my-3 flex flex-wrap items-center gap-2">
            <p>No request reserved a device in this period.</p>
            <Button variant="outline" onClick={() => { group('outcome'); measure('requests'); show(20); }}>
              Show requests by outcome
            </Button>
          </div> :
          view === 'refusals' ? <div role="status" className="my-3 flex flex-wrap items-center gap-2">
            <p>Only refusals were recorded in this period.</p>
            <Button variant="outline" onClick={() => { group('token'); measure('refusals'); show(20); }}>
              Show refusals by token
            </Button>
          </div> :
          <figure className="my-3">
            <figcaption className="font-medium">{metrics[metric]} by {by === 'mac' ? 'Mac' : groups[by].toLowerCase()}{timing && ' · ' + percentile}</figcaption>
            {typeof overall === 'object' && <p className="text-xs text-secondary">
              Overall {displayTime(overall[percentile])} · {overall.samples} samples.
              {' '}Each percentile needs at least {data.minimumSamples} samples.
            </p>}
            {metricNotes[metric] && <p className="text-xs text-secondary">{metricNotes[metric]}</p>}
            {data.unattributedRefusals > 0 && <p className="text-xs text-secondary">
              Refusals without a booking ID ({data.unattributedRefusals.toLocaleString()}) appear only in totals and token groups.
              The request count excludes them.
            </p>}
            <ol className="mt-2 grid grid-cols-1">
              {rows.slice(0, limit).map(row => <li className="grid grid-cols-1 gap-1 text-xs" key={JSON.stringify(row.key)}>
                <div className="flex flex-wrap items-baseline justify-between gap-x-4 wrap-anywhere">
                  <span>{row.label}{row.key && row.key !== row.label && <span className="text-secondary"> · {row.key}</span>}</span>
                  <span className="tabular-nums">{row.text}{row.samples != null && ' · ' + row.samples + ' samples'}</span>
                </div>
                {row.value != null && <div aria-hidden className="h-2 overflow-hidden rounded-full bg-muted">
                  <div className="h-full rounded-full bg-primary" style={{ width: row.percent + '%' }} />
                </div>}
              </li>)}
            </ol>
            {rows.length > limit && <Button className="mt-3" variant="outline" onClick={() => show(limit + 20)}>Show more groups</Button>}
          </figure>}
        {!!reasons.length && <details className="border-t border-separator pt-2 text-xs">
          <summary className="cursor-pointer font-medium">Refusal reasons</summary>
          {reasons.map(([reason, count]) => <p className="mt-1 wrap-anywhere" key={reason}>{reason} · {count}</p>)}
        </details>}
      </>;
    }}</HubPanel>
  </>;
}

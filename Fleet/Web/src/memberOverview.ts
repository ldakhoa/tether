const deviceStates = [
  ['free', 'Free'], ['person', 'In use by people'], ['agent', 'In use by agents'], ['reserved', 'Reserved'],
  ['starting', 'Starting'], ['unavailable', 'Unavailable'], ['offline', 'Mac offline'], ['unknown', 'Unknown'],
] as const;

export interface MemberOverview {
  devices: Record<typeof deviceStates[number][0] | 'total', number>;
  load: { cpu: number | null; memory: number | null; level: 'unknown' | 'calm' | 'busy' | 'overloaded'; macs: number };
  sessions: { live: number; mine: number };
  waiting: { total: number; mine: unknown[] };
}

export function fleetCounts({ devices, load, sessions, waiting }: MemberOverview) {
  const percent = (n: number | null) => n === null ? 'Unknown' : n + '%';
  return {
    summary: devices.total ? devices.free + ' of ' + devices.total + ' devices free' : 'No devices reported',
    states: deviceStates.map(([key, label]) => ({ label, count: devices[key] })),
    work: sessions.live + ' live · ' + waiting.total + ' waiting',
    readings: load.macs ? [
      'Average CPU ' + percent(load.cpu), 'Average memory ' + percent(load.memory),
      'Busiest Mac ' + load.level, load.macs + (load.macs === 1 ? ' Mac reporting' : ' Macs reporting'),
    ].join(' · ') : 'No recent load readings.',
  };
}

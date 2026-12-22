import { useEffect, useState } from 'react';
import { readBuild, type FleetBuild } from '../lib/fleetBuild.ts';
import { errorMessage } from '../types.ts';

export function useFleetBuild(id: number | null) {
  const [revision, setRevision] = useState(0);
  const [build, setBuild] = useState<FleetBuild | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setBuild(null);
    setError(null);
    if (id === null) return;
    const controller = new AbortController();
    void readBuild(id, controller.signal).then((result) => {
      if (!controller.signal.aborted) setBuild(result);
    }, (failure) => {
      if (!controller.signal.aborted) setError(`Couldn’t load the build. ${errorMessage(failure)}`);
    });
    return () => controller.abort();
  }, [id, revision]);
  return { build: build?.id === id ? build : null, error, retry: () => setRevision((value) => value + 1) };
}

export function FleetBuildBar({ id, details, refusal, device, showReview, busy, qa, install }: {
  id: number;
  details: ReturnType<typeof useFleetBuild> | null;
  refusal: string | null;
  device: { hostName: string | null; name: string } | null;
  showReview?: () => void;
  qa?: React.ReactNode;
  busy: boolean;
  install: () => void;
}) {
  const { build, error, retry } = details ?? {};
  const version = build && [build.version_name, build.build_number && `(${build.build_number})`, build.version_label].filter(Boolean).join(' ');
  const review = `/?build=${id}#builds`;
  return (
    <div className="fleet-build-bar flex flex-none flex-wrap items-center gap-2 border-b border-separator bg-control px-4 py-1.5 text-[12px] text-secondary">
      <div className="min-w-0 flex-1 basis-48 wrap-anywhere">
        <nav aria-label="Build session" className="flex flex-wrap items-center gap-x-1.5 font-medium text-accent-text">
          {build && <><a className="hover:underline" href={build.app_id ? `/?app=${build.app_id}#builds` : '/#builds'}>{build.name}</a>
            <span aria-hidden className="text-secondary">›</span></>}
          <a className="hover:underline" href={review}>{build ? version || `Build ${id}` : 'Back to build'}</a>
          {device?.hostName && <>
            <span aria-hidden className="text-secondary">›</span>
            <a className="hover:underline" href={`/?find=${encodeURIComponent(device.hostName)}#macs`}>{device.hostName}</a>
          </>}
          {device && <>
            <span aria-hidden className="text-secondary">›</span>
            <span className="text-primary" aria-current="page">{device.name}</span>
          </>}
        </nav>
        <span role={error ? 'alert' : 'status'}>
          {build ? [refusal, showReview && 'Recordings are shared with this build.'].filter(Boolean).join(' ')
            : details ? error ?? 'Loading build…' : 'Select the linked device to use this build.'}
        </span>
      </div>
      {showReview && <button type="button" className="push-button" onClick={showReview}>Build Review</button>}
      {error && <button type="button" className="push-button" onClick={retry}>Retry</button>}
      {qa !== undefined ? qa : build && !refusal && <button type="button" className="push-button" disabled={busy} onClick={install}>
        Install Build
      </button>}
    </div>
  );
}

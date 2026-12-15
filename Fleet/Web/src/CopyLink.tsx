import { Check, Link2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';

export function CopyLink({ url, name, kind }: { url: string; name: string; kind: 'session' | 'failure' | 'view' }) {
  const [status, setStatus] = useState<'idle' | 'copying' | 'copied' | 'manual'>('idle');
  useEffect(() => {
    if (status !== 'copied') return;
    const timer = window.setTimeout(() => setStatus('idle'), 2000);
    return () => window.clearTimeout(timer);
  }, [status]);
  const copied = status === 'copied';
  return <>
    <Tooltip label={copied ? 'Link copied' : `Copy ${kind} link`}>
      <Button variant="outline" size="icon" aria-label={`Copy ${kind} link for ${name}`} disabled={status === 'copying'} onClick={async () => {
        setStatus('copying');
        try {
          await navigator.clipboard.writeText(url);
          setStatus('copied');
        } catch {
          setStatus('manual');
        }
      }}>
        {copied ? <Check size={14} aria-hidden /> : <Link2 size={14} aria-hidden />}
      </Button>
    </Tooltip>
    <span role="status" className="sr-only">{copied ? 'Link copied' : status === 'manual' ? `Select the ${kind} link to copy it` : ''}</span>
    {status === 'manual' && <label className="basis-full text-xs text-secondary">Copy link manually
      <input readOnly value={url} onFocus={event => event.currentTarget.select()} className="mt-1 w-full rounded border p-1 text-foreground" />
    </label>}
  </>;
}

import { Check, Copy, Eye, EyeOff } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';

/// A secret that is shown once: covered until someone asks to see it, and copied without being seen.
/// `covered` stands in for a value that is only secret in part, such as a command with a link.
export function SecretField({ label, value, covered }: { label: string; value: string; covered?: string }) {
  const field = useRef<HTMLInputElement>(null);
  const [shown, show] = useState(false);
  const [status, setStatus] = useState<'idle' | 'copied' | 'manual'>('idle');
  useEffect(() => {
    if (status === 'copied') {
      const timer = window.setTimeout(() => setStatus('idle'), 2000);
      return () => window.clearTimeout(timer);
    }
    // Without the clipboard the value has to be on show to be copied by hand.
    if (status === 'manual') field.current?.select();
  }, [status]);
  const action = `${shown ? 'Hide' : 'Show'} ${label.toLowerCase()}`;
  const Icon = shown ? EyeOff : Eye;
  return <div className="my-3">
    <div className="secret-field flex items-center gap-2">
      <Input ref={field} readOnly aria-label={label} autoComplete="off" spellCheck={false} className="font-mono"
        type={shown || covered ? 'text' : 'password'} value={shown ? value : covered ?? value}
        onFocus={event => { if (shown) event.target.select(); }} />
      <Tooltip label={action}><Button variant="outline" size="icon" aria-label={action} aria-pressed={shown}
        onClick={() => show(!shown)}><Icon size={15} aria-hidden /></Button></Tooltip>
      <Button variant="outline" aria-label={`Copy ${label.toLowerCase()}`} onClick={async () => {
        try {
          await navigator.clipboard.writeText(value);
          setStatus('copied');
        } catch {
          show(true);
          setStatus('manual');
        }
      }}>{status === 'copied' ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}Copy</Button>
    </div>
    <p role="status" className={status === 'manual' ? 'mt-1 text-xs text-secondary' : 'sr-only'}>
      {status === 'copied' ? 'Copied' : status === 'manual' ? 'Copy the selected text by hand.' : ''}
    </p>
  </div>;
}

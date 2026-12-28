// Modal sheet displaying a captured screenshot PNG with Copy, Download and Done buttons, and the
// Mac's Include Device Frame choice (kept by the page, also in Settings ▸ Capture): the framed
// picture is drawn by the page (lib/framedScreenshot).

import { Check, Copy, Download } from 'lucide-react';
import { useEffect, useState } from 'react';
import type { Screenshot } from '../types.ts';
import { DialogError, useModal } from '../ui/MacDialog.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { GlassControls } from '../ui/WindowGlass.tsx';

interface ScreenshotDialogProps {
  screenshot: Screenshot | null;
  /** Settings ▸ Capture's choice, which the sheet's own switch changes too. */
  withFrame: boolean;
  onWithFrameChange: (included: boolean) => void;
  onClose: () => void;
}

export function ScreenshotDialog({ screenshot, withFrame, onWithFrameChange, onClose }: ScreenshotDialogProps) {
  const dialogRef = useModal(!!screenshot);
  const [copyResult, setCopyResult] = useState<{ url: string; ok: boolean } | null>(null);
  const framed = withFrame ? screenshot?.framed ?? null : null;
  const shown = framed ?? screenshot;
  const copied = copyResult && copyResult.url === shown?.url ? copyResult.ok : null;

  useEffect(() => {
    if (!copyResult?.ok) return;
    const timer = setTimeout(() => setCopyResult(null), 1800);
    return () => clearTimeout(timer);
  }, [copyResult]);

  async function copyImage() {
    if (!shown?.blob || typeof ClipboardItem === 'undefined') return;
    try {
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': shown.blob })]);
      setCopyResult({ url: shown.url, ok: true });
    } catch {
      setCopyResult({ url: shown.url, ok: false });
    }
  }

  return (
    <dialog
      ref={dialogRef}
      id="screenshot-dialog"
      className="dialog screenshot-dialog"
      aria-label="Screenshot"
      onClose={onClose}
    >
      <img
        id="screenshot-image"
        src={shown?.url || undefined}
        alt={screenshot ? `Screenshot of ${screenshot.deviceName}` : ''}
      />
      <div className="flex flex-wrap items-center justify-between gap-3 mt-3">
        {copied === false && (
          <DialogError message="The browser couldn’t copy the screenshot. Use Download to save it." />
        )}
        <div className="flex flex-wrap items-center gap-3 min-w-0">
          <span className="text-[11.5px] text-secondary truncate max-w-[200px]">
            {screenshot?.filename ?? ''}
          </span>
          {screenshot?.framed && (
            <GlassControls className="flex items-center gap-1.5 text-[11.5px] flex-none">
              <label htmlFor="screenshot-frame">Include Device Frame</label>
              <MacSwitch
                id="screenshot-frame"
                checked={withFrame}
                ariaLabel="Include Device Frame"
                onCheckedChange={onWithFrameChange}
              />
            </GlassControls>
          )}
        </div>
        <div className="dialog-actions ml-auto">
          {typeof ClipboardItem !== 'undefined' && (
            <button
              type="button"
              className="push-button min-w-[6.5em]"
              onClick={() => void copyImage()}
            >
              {copied
                ? <Check className="w-3.5 h-3.5 text-success" strokeWidth={2.2} aria-hidden />
                : <Copy className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />}
              {copied ? 'Copied' : 'Copy'}
            </button>
          )}
          <a
            id="screenshot-download"
            className="push-button"
            href={shown?.url ?? '#'}
            download={screenshot?.filename ?? ''}
          >
            <Download className="w-3.5 h-3.5" strokeWidth={1.9} aria-hidden />
            Download
          </a>
          <button
            id="screenshot-close"
            type="button"
            className="push-button primary"
            onClick={() => dialogRef.current?.close()}
          >
            Done
          </button>
        </div>
      </div>
    </dialog>
  );
}

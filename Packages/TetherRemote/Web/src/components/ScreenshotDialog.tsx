// Modal sheet displaying a captured screenshot PNG with Copy, Download and Done buttons, and the
// Mac's Include Device Frame choice: the framed picture is drawn by the page (lib/framedScreenshot).

import { Check, Copy, Download } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { Screenshot } from '../types.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';

const FRAME_CHOICE_KEY = 'tether.remote.screenshotFrame';

function readFrameChoice(): boolean {
  try {
    return localStorage.getItem(FRAME_CHOICE_KEY) === 'true';
  } catch {
    return false;
  }
}

export function ScreenshotDialog({ screenshot, onClose }: { screenshot: Screenshot | null; onClose: () => void }) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [copied, setCopied] = useState(false);
  const [withFrame, setWithFrame] = useState(readFrameChoice);
  const framed = withFrame ? screenshot?.framed ?? null : null;
  const shown = framed ?? (screenshot ? { url: screenshot.url, blob: screenshot.blob } : null);

  function chooseFrame(next: boolean) {
    setWithFrame(next);
    try {
      localStorage.setItem(FRAME_CHOICE_KEY, String(next));
    } catch {
      // The choice lasts for this page only.
    }
  }

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (screenshot) {
      setCopied(false);
      if (!dialog.open) dialog.showModal();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [screenshot]);

  async function copyImage() {
    if (!shown?.blob || typeof ClipboardItem === 'undefined') return;
    try {
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': shown.blob })]);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard write unavailable or blocked.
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
      <div className="flex items-center justify-between gap-3 mt-3">
        <div className="flex items-center gap-3 min-w-0">
          <span className="text-[11.5px] text-secondary truncate max-w-[200px]">
            {screenshot?.filename ?? ''}
          </span>
          {screenshot?.framed && (
            <div className="flex items-center gap-1.5 text-[11.5px] flex-none">
              <span>Include Device Frame</span>
              <MacSwitch
                id="screenshot-frame"
                checked={withFrame}
                ariaLabel="Include Device Frame"
                onCheckedChange={chooseFrame}
              />
            </div>
          )}
        </div>
        <div className="flex items-center gap-2 flex-none">
          {typeof ClipboardItem !== 'undefined' && (
            <button
              type="button"
              className="push-button"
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

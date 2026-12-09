// Modal sheet displaying a captured screenshot PNG with Copy, Download and Done buttons.

import { Check, Copy, Download } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { Screenshot } from '../types.ts';

export function ScreenshotDialog({ screenshot, onClose }: { screenshot: Screenshot | null; onClose: () => void }) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [copied, setCopied] = useState(false);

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
    if (!screenshot?.blob || typeof ClipboardItem === 'undefined') return;
    try {
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': screenshot.blob })]);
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
        src={screenshot?.url || undefined}
        alt={screenshot ? `Screenshot of ${screenshot.deviceName}` : ''}
      />
      <div className="flex items-center justify-between gap-3 mt-3">
        <span className="text-[11.5px] text-secondary truncate max-w-[200px]">
          {screenshot?.filename ?? ''}
        </span>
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
            href={screenshot?.url ?? '#'}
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

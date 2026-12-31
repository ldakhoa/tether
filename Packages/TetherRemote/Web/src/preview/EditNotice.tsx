import { useSyncExternalStore } from 'react';
import { editNews, firstProblem, onEditNews } from './edits.ts';
import './preview.css';

/** Why the app on the screen is not the one in the editor. Nothing while the two are the same. */
export function EditNotice() {
  const { status, message } = useSyncExternalStore(onEditNews, editNews);
  if (status === 'ready') return <div role="status" />;
  return (
    <div role="status">
      <div className="edit-notice">
        <strong>{status === 'failed' ? 'Couldn’t Build Your Edit' : 'Building Your App Again'}</strong>
        <p>{firstProblem(message)}</p>
        {status === 'failed' && <p className="edit-notice-hint">The app keeps running without it. Save a fix to continue.</p>}
        {status === 'failed' && message.includes('\n') && <details><summary>Compiler Output</summary><pre tabIndex={0}>{message}</pre></details>}
      </div>
    </div>
  );
}

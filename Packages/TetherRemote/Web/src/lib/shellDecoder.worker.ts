// The worker that decodes iPhone Duo shells off the page's main thread (see `shellDecoder.ts`).

import { decodeShellPng } from './shellPng.ts';
import type { DecodeReply, DecodeRequest } from './shellDecoder.ts';

interface WorkerScope {
  onmessage: ((event: MessageEvent<DecodeRequest>) => void) | null;
  postMessage(message: DecodeReply, transfer?: Transferable[]): void;
}

const scope = globalThis as unknown as WorkerScope;

scope.onmessage = ({ data }) => {
  decodeShellPng(data.png).then(
    ({ width, height, pixels }) => {
      // The pixels move to the page with their buffer rather than being copied.
      scope.postMessage({
        id: data.id,
        width,
        height,
        buffer: pixels.buffer,
        length: pixels.length,
      }, [pixels.buffer]);
    },
    (error: unknown) => {
      scope.postMessage({ id: data.id, error: error instanceof Error ? error.message : String(error) });
    },
  );
};

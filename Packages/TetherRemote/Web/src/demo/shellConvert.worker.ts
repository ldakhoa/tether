// The worker that turns the demo's recorded shells into PNG off the page's main thread (see
// `shellLibrary.ts`).

import { webpToPng, type ConvertReply, type ConvertRequest } from './shellConvert.ts';

interface WorkerScope {
  onmessage: ((event: MessageEvent<ConvertRequest>) => void) | null;
  postMessage(message: ConvertReply, transfer?: Transferable[]): void;
}

const scope = globalThis as unknown as WorkerScope;

scope.onmessage = ({ data }) => {
  void (async () => {
    try {
      for (const [index, image] of data.images.entries()) {
        const png = await webpToPng(image);
        scope.postMessage({ index, png }, [png.buffer]);
      }
      scope.postMessage({ done: true });
    } catch (error) {
      scope.postMessage({ error: error instanceof Error ? error.message : String(error) });
    }
  })();
};
